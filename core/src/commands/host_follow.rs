//! 遠端的設定跟著這台電腦 (`docs/hosts.md`「設定跟著」)。這台 (被跟著的) 把設定做成一份 [`Manifest`]，連上時與改變時
//! 經 SSH 送出；遠端 (跟著的) 收齊、檢查後套用，回報做到哪裡與還缺哪些 Secret。
//!
//! 送的只有雜湊時，遠端回答還需要哪些內容，再分段送：中斷後從頭問一次就能接著送。
//! 秘密與金鑰不在其中；依機器而定的設定 ([`uran_web_proto::wire::OWN_KEYS`]) 留在各台。

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uran_web_proto::wire::{ExtraKind, FollowExtra, FollowMissing, FollowView, MissingKind, Op};

use super::web::{self, OpResult};
use super::{Context, daemon, env_components, envs, policy, services};
use crate::agents::{self, COORDINATE_ALL, Files as Place, PermanentForward};
use crate::assets::{self, sha256_hex};
use crate::config::{Config, WebConfig};
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::sanitize::{self, terminal_safe};
use crate::tasks::Store;
use crate::{claude, env_claude, registry, secrets, vault};

/// 一段內容的上限 (base64 後仍小於 op 協定一行的上限)
const PART: usize = 512 * 1024;
const MAX_MANIFEST: u64 = 8 * 1024 * 1024;
/// 一次最多要幾份內容
const MAX_NEED: usize = 64;
const MAX_RENAMES: usize = 64;
/// 元件裝不起來時多久再試
const COMPONENT_RETRY: Duration = Duration::from_secs(600);

/// 這台改過的名稱 (給跟著的電腦)
const RENAMES: &str = "follow-renames.toml";
/// 跟著的一方的資料：上次套用的 `base.json`、送來過的設定 `known.json`、收到的內容 `parts/`、開始跟著之前的 `before/`
const DIR: &str = "state/follow";

// ---------------------------------------------------------------- 內容

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Blob {
    sha256: String,
    size: u64,
}

impl Blob {
    fn of(data: &[u8]) -> Self {
        Self {
            sha256: sha256_hex(data),
            size: data.len() as u64,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Renamed {
    Agent,
    Environment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    seq: u64,
    kind: Renamed,
    from: String,
    to: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Renames {
    list: Vec<Rename>,
}

/// 一份設定：跟著的部分 (其他欄位為預設值) 與檔案的雜湊
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    config: Config,
    /// `~/.uran/claude/`：相對路徑 → 內容
    claude: BTreeMap<String, Blob>,
    /// Agent 的 `settings.json`
    agents: BTreeMap<String, Blob>,
    /// Environment 的 `CLAUDE.md`、`settings.json`
    memory: BTreeMap<String, Blob>,
    settings: BTreeMap<String, Blob>,
    /// SSH 金鑰的名稱 (只用來列出那一台缺少的)
    ssh: Vec<String>,
    /// 各金鑰所屬的 Environment (列出缺少的時候，連到那個 Environment 加入)
    #[serde(default)]
    ssh_env: BTreeMap<String, String>,
    renames: Vec<Rename>,
    /// 那一台的主對話可以指揮的這台的 Agent，與這台轉送的其他主機的 (`uran host direct`)
    directs: Vec<String>,
    /// 那一台的對外網路經這台，與另外只給它的 (`uran host egress`)；`None` 為它自己連
    #[serde(default, skip_serializing_if = "Option::is_none")]
    uplink: Option<Vec<String>>,
}

impl Manifest {
    fn blobs(&self) -> impl Iterator<Item = &Blob> {
        self.claude
            .values()
            .chain(self.agents.values())
            .chain(self.memory.values())
            .chain(self.settings.values())
    }
}

/// 送往跟著的電腦的請求：目前這份的雜湊；`part` 為其中一段內容
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    part: Option<Part>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    sha256: String,
    offset: u64,
    size: u64,
    data: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    /// 還需要的內容；空的時候 `view` 是套用的結果
    need: Vec<String>,
    view: FollowView,
}

// ---------------------------------------------------------------- 被跟著的一方

/// 記下改名：跟著的電腦照著改名，而不是刪掉再新增 (對話與檔案才留得住)。寫不進去只警告
pub fn renamed(home: &Home, kind: Renamed, from: &str, to: &str) {
    let add = || -> Result<()> {
        let mut r: Renames = home::read_state_for_update(home, RENAMES)?.unwrap_or_default();
        let seq = r.list.last().map_or(1, |x| x.seq + 1);
        r.list.push(Rename {
            seq,
            kind,
            from: from.into(),
            to: to.into(),
        });
        let extra = r.list.len().saturating_sub(MAX_RENAMES);
        r.list.drain(..extra);
        home::write_state(home, RENAMES, &r)
    };
    if let Err(e) = add() {
        eprintln!("[uran] warning: {}", terminal_safe(&e.0));
    }
}

/// `cfg` 中跟著的部分
fn shared(cfg: &Config) -> Config {
    let own = Config::default();
    let mut c = cfg.clone();
    c.engine = own.engine;
    c.auto_restart = own.auto_restart;
    c.workspace = None;
    c.updates = own.updates;
    c.backup = own.backup;
    c.cleanup = own.cleanup;
    c.ssh.clear();
    c.hosts.clear();
    c.host_access = own.host_access;
    c.pending_migration = None;
    c.agent.memory = own.agent.memory;
    c.agent.cpus = own.agent.cpus;
    c.agent.prevent_sleep = own.agent.prevent_sleep;
    c.agent.vm_cache = own.agent.vm_cache;
    c.db.forward = None;
    c.gitlab.enabled = false;
    c.github.enabled = false;
    c.web = web_shared(&own.web, &cfg.web);
    for e in c.environments.values_mut() {
        e.slot = 0;
    }
    for a in c.agents.values_mut() {
        a.files = Default::default();
        for l in [&mut a.coordinates, &mut a.handoff_to] {
            l.retain(|n| agents::host_agent(n).is_none());
        }
    }
    c
}

/// `own` 的登入與位址，加上 `from` 的對話設定
fn web_shared(own: &WebConfig, from: &WebConfig) -> WebConfig {
    WebConfig {
        chat_minutes: from.chat_minutes,
        background_minutes: from.background_minutes,
        self_wakes: from.self_wakes,
        watch_wakes_per_day: from.watch_wakes_per_day,
        watch_pipelines: from.watch_pipelines,
        chat_images: from.chat_images,
        suggest_replies: from.suggest_replies,
        reply: from.reply,
        agent_reply: from.agent_reply,
        artifacts: from.artifacts,
        artifact_comments: from.artifact_comments,
        relay_words: from.relay_words,
        step_reminder: from.step_reminder,
        ..own.clone()
    }
}

/// 檔案的大小、時間與 inode：沒有改變時不必重讀
fn stamp(home: &Home) -> String {
    fn walk(p: &Path, depth: usize, out: &mut String) {
        let Ok(m) = std::fs::symlink_metadata(p) else { return };
        if m.is_dir() {
            let Ok(d) = std::fs::read_dir(p) else { return };
            let mut names: Vec<PathBuf> = d.flatten().map(|e| e.path()).collect();
            names.sort();
            if depth < claude::MAX_SOURCE_DEPTH {
                names.iter().for_each(|n| walk(n, depth + 1, out));
            }
            return;
        }
        // 開 session 前產生的，不是設定
        if p.file_name()
            .is_some_and(|n| n.as_encoded_bytes().starts_with(b"session"))
            && depth == 2
        {
            return;
        }
        out.push_str(&format!(
            "{}\0{} {} {} {}\n",
            p.display(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ino()
        ));
    }
    let mut out = String::new();
    for p in [claude::DIR, claude::AGENTS_DIR, claude::ENVIRONMENTS_DIR] {
        walk(&home.path(p), 0, &mut out);
    }
    sha256_hex(out.as_bytes())
}

/// 目前的設定與檔案 (不含 `directs`)
fn collect(home: &Home, cfg: &Config) -> Result<Manifest> {
    let mut m = Manifest {
        config: shared(cfg),
        claude: claude::read(home)?
            .into_iter()
            .map(|(p, d)| (p, Blob::of(&d)))
            .collect(),
        agents: BTreeMap::new(),
        memory: BTreeMap::new(),
        settings: BTreeMap::new(),
        ssh: cfg.ssh.keys().cloned().collect(),
        ssh_env: cfg
            .ssh
            .iter()
            .map(|(n, k)| (n.clone(), k.environment.clone()))
            .collect(),
        renames: home::read_state::<Renames>(home, RENAMES).unwrap_or_default().list,
        directs: Vec::new(),
        uplink: None,
    };
    for a in cfg.agents.keys() {
        claude::ensure_agent_settings(home, a)?;
        m.agents
            .insert(a.clone(), Blob::of(claude::read_agent_settings(home, a)?.as_bytes()));
    }
    for e in agents::environment_names(&cfg.environments) {
        claude::ensure_environment_memory(home, &e)?;
        let text = claude::read_environment_memory(home, &e)?;
        m.memory.insert(e.clone(), Blob::of(text.as_bytes()));
        let text = env_claude::read_settings(home, &e)?;
        m.settings.insert(e, Blob::of(text.as_bytes()));
    }
    Ok(m)
}

/// `sha` 的內容；讀出來已經不同時為 `None` (下一輪重新做一份)
fn content(home: &Home, m: &Manifest, sha: &str) -> Option<Vec<u8>> {
    let named = |l: &BTreeMap<String, Blob>| l.iter().find(|(_, b)| b.sha256 == sha).map(|(n, _)| n.clone());
    let data = if let Some(p) = named(&m.claude) {
        claude::read_asset(&claude::dir(home).join(p)).ok()?
    } else if let Some(a) = named(&m.agents) {
        claude::read_agent_settings(home, &a).ok()?.into_bytes()
    } else if let Some(e) = named(&m.memory) {
        claude::read_environment_memory(home, &e).ok()?.into_bytes()
    } else {
        env_claude::read_settings(home, &named(&m.settings)?).ok()?.into_bytes()
    };
    (sha256_hex(&data) == sha).then_some(data)
}

/// 各主機共用：檔案與設定沒有改變時不重讀
type Cached = Option<(String, Arc<Manifest>)>;
static CACHE: Mutex<Cached> = Mutex::new(None);

fn current(home: &Home, cfg: &Config) -> Result<Arc<Manifest>> {
    let text = toml::to_string(cfg).map_err(|e| Error::new(e.to_string()))?;
    let renames = home::read_state::<Renames>(home, RENAMES).and_then(|r| r.list.last().map(|x| x.seq));
    let key = sha256_hex(format!("{}\0{}\0{text}\0{renames:?}", home.root.display(), stamp(home)).as_bytes());
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((k, m)) = c.as_ref()
        && *k == key
    {
        return Ok(m.clone());
    }
    let m = Arc::new(collect(home, cfg)?);
    // 沒有的檔案會先建立，所以重算
    let key = sha256_hex(format!("{}\0{}\0{text}\0{renames:?}", home.root.display(), stamp(home)).as_bytes());
    *c = Some((key, m.clone()));
    Ok(m)
}

/// 跟著的一台目前的進度 (每條連線一份)
#[derive(Default)]
pub struct Progress {
    /// 上次問到結果的那一份與時間
    asked: Option<(String, Instant)>,
    done: bool,
}

/// 沒有改變時多久再確認一次；還沒完成時較短
const VERIFY: Duration = Duration::from_secs(15);
const RETRY: Duration = Duration::from_secs(5);

impl Progress {
    /// 送一輪。`send`：送到那一台，回傳它的回答。沒有需要做的為 `None`
    pub fn round(
        &mut self,
        home: &Home,
        host: &str,
        send: &dyn Fn(Value) -> OpResult,
    ) -> std::result::Result<Option<FollowView>, String> {
        let cfg = Config::load_readonly(home).map_err(|e| e.0)?;
        if cfg.pending_migration.is_some() {
            return Err("the settings here need a confirmed migration first (uran config migrate --yes)".into());
        }
        if cfg.host_access.follows.is_some() {
            return Err("the settings here follow another computer, so they are not passed on".into());
        }
        let Some(h) = cfg.hosts.get(host) else { return Ok(None) };
        let mut m = (*current(home, &cfg).map_err(|e| e.0)?).clone();
        m.directs = match h.directs.iter().any(|d| d == COORDINATE_ALL) {
            true => {
                let far = h.directs.iter().filter(|d| agents::host_agent(d).is_some());
                cfg.agents.keys().chain(far).cloned().collect()
            }
            false => h.directs.clone(),
        };
        m.uplink = h.egress.as_ref().map(|e| e.allow.clone());
        let body = serde_json::to_vec(&m).map_err(|e| e.to_string())?;
        let hash = sha256_hex(&body);
        let every = if self.done { VERIFY } else { RETRY };
        if self
            .asked
            .as_ref()
            .is_some_and(|(asked, at)| *asked == hash && at.elapsed() < every)
        {
            return Ok(None);
        }
        let ask = |part: Option<Part>| -> std::result::Result<Answer, String> {
            let call = Call {
                hash: hash.clone(),
                part,
            };
            let v = send(serde_json::to_value(call).map_err(|e| e.to_string())?)?;
            serde_json::from_value(v).map_err(|e| e.to_string())
        };
        self.asked = Some((hash.clone(), Instant::now()));
        self.done = false;
        let mut sent = BTreeSet::new();
        loop {
            let answer = ask(None)?;
            if answer.need.is_empty() {
                self.asked = Some((hash, Instant::now()));
                self.done = answer.view.done;
                return Ok(Some(answer.view));
            }
            for sha in answer.need {
                // 同一份要兩次：那一台收到的對不起來
                if !sent.insert(sha.clone()) {
                    return Err("the settings did not arrive whole; trying again".into());
                }
                let data = match sha == hash {
                    true => body.clone(),
                    false => {
                        content(home, &m, &sha).ok_or("the settings changed while they were sent; trying again")?
                    }
                };
                let mut offset = 0;
                loop {
                    let end = (offset + PART).min(data.len());
                    ask(Some(Part {
                        sha256: sha.clone(),
                        offset: offset as u64,
                        size: data.len() as u64,
                        data: sanitize::base64(&data[offset..end]),
                    }))?;
                    offset = end;
                    if offset == data.len() {
                        break;
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------- 跟著的一方：清單與合併

/// 全域 (`env` 為 `None`) 或一個 Environment 的清單
fn list(cfg: &Config, env: Option<&str>, kind: ExtraKind) -> Vec<String> {
    let Some(env) = env else {
        return match kind {
            ExtraKind::Domain => assets::effective_allowlist(cfg),
            ExtraKind::Npm => cfg.package.npm.clone(),
            ExtraKind::Nuget => cfg.package.nuget.clone(),
            ExtraKind::Pypi => cfg.package.pypi.clone(),
            ExtraKind::Forward | ExtraKind::Component => Vec::new(),
        };
    };
    let Some(e) = agents::environment(&cfg.environments, env) else {
        return Vec::new();
    };
    match kind {
        ExtraKind::Domain => e.domains.clone(),
        ExtraKind::Npm => e.npm.clone(),
        ExtraKind::Nuget => e.nuget.clone(),
        ExtraKind::Pypi => e.pypi.clone(),
        ExtraKind::Forward => e.forwards.iter().map(PermanentForward::to_string).collect(),
        ExtraKind::Component => e.components.clone(),
    }
}

/// 全域清單中暫停的
fn paused_list(cfg: &mut Config, kind: ExtraKind) -> Option<&mut Vec<String>> {
    match kind {
        ExtraKind::Domain => Some(&mut cfg.network_paused),
        ExtraKind::Npm => Some(&mut cfg.package.npm_paused),
        ExtraKind::Nuget => Some(&mut cfg.package.nuget_paused),
        ExtraKind::Pypi => Some(&mut cfg.package.pypi_paused),
        ExtraKind::Forward | ExtraKind::Component => None,
    }
}

fn set_list(cfg: &mut Config, env: Option<&str>, kind: ExtraKind, v: Vec<String>) {
    let Some(env) = env else {
        match kind {
            ExtraKind::Domain => cfg.network = Some(v),
            ExtraKind::Npm => cfg.package.npm = v,
            ExtraKind::Nuget => cfg.package.nuget = v,
            ExtraKind::Pypi => cfg.package.pypi = v,
            ExtraKind::Forward | ExtraKind::Component => {}
        }
        return;
    };
    let e = cfg.environments.entry(env.to_string()).or_default();
    match kind {
        ExtraKind::Domain => e.domains = v,
        ExtraKind::Npm => e.npm = v,
        ExtraKind::Nuget => e.nuget = v,
        ExtraKind::Pypi => e.pypi = v,
        ExtraKind::Forward => e.forwards = v.iter().filter_map(|p| PermanentForward::parse(p).ok()).collect(),
        ExtraKind::Component => e.components = v,
    }
}

const KINDS: [ExtraKind; 6] = [
    ExtraKind::Domain,
    ExtraKind::Npm,
    ExtraKind::Nuget,
    ExtraKind::Pypi,
    ExtraKind::Forward,
    ExtraKind::Component,
];

/// 這台在 `known` (送來過的設定) 之外的項目：核准這裡的 Agent 時加入的。還沒有套用過時沒有
fn extras_of(cfg: &Config, known: &[Config]) -> Vec<(Option<String>, ExtraKind, String)> {
    let mut out = Vec::new();
    if known.is_empty() {
        return out;
    }
    let envs = agents::environment_names(&cfg.environments);
    for env in std::iter::once(None).chain(envs.into_iter().map(Some)) {
        // 只在這台的 Environment 整個都是自己的
        if let Some(e) = &env
            && !known.iter().any(|k| agents::environment(&k.environments, e).is_some())
        {
            continue;
        }
        for kind in KINDS {
            let theirs: BTreeSet<String> = known.iter().flat_map(|k| list(k, env.as_deref(), kind)).collect();
            let mine = list(cfg, env.as_deref(), kind);
            out.extend(
                mine.into_iter()
                    .filter(|v| !theirs.contains(v))
                    .map(|v| (env.clone(), kind, v)),
            );
        }
    }
    out
}

/// `cur` 換成 `m` 的設定之後：留下這台自己的設定，與另外允許的項目。這台多出來的 Agent、Environment 也留著，
/// 由呼叫端決定要不要刪除；元件要先安裝，所以也不變 ([`components`])。
/// `name`：那台電腦在這裡的名稱；`token`：這台設定了 GitLab 的 token
fn merge(cur: &Config, m: &Manifest, known: &[Config], name: Option<&str>, token: bool) -> Result<Config> {
    let theirs = &m.config;
    let mut c = theirs.clone();
    c.engine = cur.engine;
    c.auto_restart = cur.auto_restart;
    c.workspace = cur.workspace.clone();
    c.updates = cur.updates.clone();
    c.backup = cur.backup.clone();
    c.cleanup = cur.cleanup.clone();
    c.ssh = cur.ssh.clone();
    c.hosts = cur.hosts.clone();
    c.host_access = cur.host_access.clone();
    c.host_access.uplink = m.uplink.is_some();
    c.agent.memory = cur.agent.memory.clone();
    c.agent.cpus = cur.agent.cpus.clone();
    c.agent.prevent_sleep = cur.agent.prevent_sleep;
    c.agent.vm_cache = cur.agent.vm_cache;
    for (n, a) in &mut c.agents {
        a.files = cur.agents.get(n).map_or_else(Default::default, |x| x.files);
    }
    c.db.forward = cur.db.forward;
    c.web = web_shared(&cur.web, &theirs.web);
    // token 只給它原本的 GitLab：網址不同時整段都是這台自己的
    if token && !cur.gitlab.url.is_empty() && cur.gitlab.url != theirs.gitlab.url {
        c.gitlab = cur.gitlab.clone();
    } else {
        c.gitlab.enabled = cur.gitlab.enabled;
        c.gitlab.since = cur.gitlab.since.clone();
        if token {
            c.gitlab.bot_username = cur.gitlab.bot_username.clone();
        }
        if theirs.gitlab.url.is_empty() {
            c.gitlab.url = cur.gitlab.url.clone();
        }
    }
    c.github.enabled = cur.github.enabled;
    if cur.github.app_id != 0 {
        c.github.app_id = cur.github.app_id;
    }
    for (env, e) in &mut c.environments {
        let old = agents::environment(&cur.environments, env);
        e.slot = old.map_or(0, |o| o.slot);
        e.components = old.map(|o| o.components.clone()).unwrap_or_default();
    }
    for (env, e) in &cur.environments {
        if env == agents::DEFAULT_ENV {
            // 沒有寫在設定裡的為預設值；元件要先移除
            let d = c.environments.entry(env.clone()).or_default();
            d.components = e.components.clone();
        } else {
            c.environments.entry(env.clone()).or_insert_with(|| e.clone());
        }
    }
    let new: Vec<String> = c
        .environments
        .iter()
        .filter(|(n, e)| e.slot == 0 && *n != agents::DEFAULT_ENV)
        .map(|(n, _)| n.clone())
        .collect();
    for n in new {
        let slot = agents::next_slot(&c.environments)?;
        c.environments.get_mut(&n).expect("listed above").slot = slot;
    }
    for (agent, a) in &mut c.agents {
        {
            let all = |l: &[String], x: &String| l.iter().any(|n| n == COORDINATE_ALL || n == x);
            let far = |on: bool, l: &[String]| -> Vec<String> {
                m.directs
                    .iter()
                    .filter(|x| on && (all(l, x) || *x == agent))
                    .filter_map(|x| match agents::host_agent(x) {
                        Some(_) => Some(x.clone()),
                        // 沒有為那一台取名時指不到它的 Agent
                        None => name.map(|n| agents::far_name(n, x)),
                    })
                    .collect()
            };
            let coordinates = far(a.has_mode(agents::MODE_COORDINATE), &a.coordinates);
            let handoff = far(!a.handoff_to.is_empty(), &a.handoff_to);
            a.coordinates.extend(coordinates);
            a.handoff_to.extend(handoff);
            a.coordinates.truncate(agents::MAX_COORDINATES);
            a.handoff_to.truncate(agents::MAX_COORDINATES);
        }
    }
    for (n, a) in &cur.agents {
        c.agents.entry(n.clone()).or_insert_with(|| a.clone());
    }
    for (env, kind, v) in extras_of(cur, known) {
        let env = env.as_deref();
        let mut l = list(&c, env, kind);
        // 同一個 port、同一個 HTTPS 名稱只能屬於一個 Environment
        let taken = kind == ExtraKind::Forward && PermanentForward::parse(&v).is_ok_and(|f| forwarded(theirs, &f));
        if kind == ExtraKind::Component || taken || l.contains(&v) {
            continue;
        }
        // 這台暫停的保持暫停
        if env.is_none()
            && let Some(p) = paused_list(&mut c, kind)
            && paused_list(&mut cur.clone(), kind).is_some_and(|l| l.contains(&v))
            && !p.contains(&v)
        {
            p.push(v.clone());
        }
        l.push(v);
        set_list(&mut c, env, kind, l);
    }
    Ok(c)
}

/// 主機的 port 或 HTTPS 名稱已由 `cfg` 的永久轉送使用
fn forwarded(cfg: &Config, f: &PermanentForward) -> bool {
    let mut all = cfg.environments.values().flat_map(|e| &e.forwards);
    match f.host() {
        Some(h) => all.any(|x| x.host() == Some(h)),
        None => all.any(|x| x == f),
    }
}

/// 每個 Environment 要裝的元件與目前不同的
fn components(cur: &Config, theirs: &Config, known: &[Config]) -> Vec<(String, Vec<String>)> {
    let extras = extras_of(cur, known);
    agents::environment_names(&theirs.environments)
        .into_iter()
        .filter_map(|env| {
            let mut want = list(theirs, Some(&env), ExtraKind::Component);
            for (e, kind, v) in &extras {
                if e.as_deref() == Some(&env) && *kind == ExtraKind::Component && !want.contains(v) {
                    want.push(v.clone());
                }
            }
            (want != list(cur, Some(&env), ExtraKind::Component)).then_some((env, want))
        })
        .collect()
}

// ---------------------------------------------------------------- 跟著的一方：資料

fn file(home: &Home, name: &str) -> PathBuf {
    home.path(DIR).join(name)
}

fn read_json<T: serde::de::DeserializeOwned>(home: &Home, name: &str) -> Option<T> {
    let p = file(home, name);
    home::check_private(&p, false).ok()?;
    serde_json::from_slice(&std::fs::read(p).ok()?).ok()
}

fn write_json<T: Serialize>(home: &Home, name: &str, v: &T) -> Result<()> {
    home::create_dirs_nofollow(&home.root, Path::new(DIR))?;
    let body = serde_json::to_vec(v).map_err(|e| Error::new(e.to_string()))?;
    home::write_atomic(&file(home, name), &body)
}

/// 送來過的設定：上次完成的，與之後還沒做完的 (中斷，或有還不能刪的)。都不在其中的才是這台另外允許的
fn known(home: &Home) -> Vec<Config> {
    read_json(home, KNOWN).unwrap_or_default()
}

/// 上次套用的
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Applied {
    hash: String,
    /// 套用後的 [`stamp`]
    files: String,
    /// 處理過的改名
    renames: u64,
    /// 存檔了，還沒套用到執行中的服務
    services: bool,
}

const APPLIED: &str = "follow.toml";
const BASE: &str = "base.json";
const KNOWN: &str = "known.json";

const BEFORE: &str = "before";

/// 不再跟著，或改跟著另一台：之後重新開始。原本設定的備份留著
pub fn forget(home: &Home) -> Result<()> {
    for n in ["parts", BASE, KNOWN] {
        assets::remove_tree(&file(home, n))?;
    }
    home::remove_state(home, APPLIED)
}

fn valid_sha(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 收到的內容 (檔名是檢查過的雜湊)
fn received(home: &Home, b: &Blob) -> Option<Vec<u8>> {
    let p = file(home, "parts").join(&b.sha256);
    home::check_private(&p, false).ok()?;
    let data = std::fs::read(p).ok()?;
    (data.len() as u64 == b.size && sha256_hex(&data) == b.sha256).then_some(data)
}

/// 正在收的那一份
fn incoming(home: &Home, hash: &str) -> Option<Manifest> {
    let p = file(home, "parts").join(hash);
    let size = std::fs::metadata(&p).ok()?.len();
    let data = received(
        home,
        &Blob {
            sha256: hash.into(),
            size,
        },
    )?;
    serde_json::from_slice(&data).ok()
}

fn put(home: &Home, hash: &str, p: &Part) -> Result<()> {
    let bad = || Error::new("follow: invalid part");
    // 只收要過的：這一份設定，或它列出的檔案
    let max = if p.sha256 == hash {
        MAX_MANIFEST
    } else {
        let m = incoming(home, hash).ok_or_else(bad)?;
        m.blobs().find(|b| b.sha256 == p.sha256).ok_or_else(bad)?.size
    };
    let data = crate::tls::base64_decode(&p.data).ok_or_else(bad)?;
    let end = p.offset.checked_add(data.len() as u64).ok_or_else(bad)?;
    if p.size > max.min(claude::MAX_ASSET_BYTES) || data.len() > PART || end > p.size {
        return Err(bad());
    }
    let dir = home::create_dirs_nofollow(&home.root, &Path::new(DIR).join("parts"))?;
    let part = dir.join(format!("{}.part", p.sha256));
    if p.offset == 0 {
        let _ = std::fs::remove_file(&part);
        home::write_new_private(&part, &data)?;
    } else {
        let mut f = home::open_append_nofollow(&part)?;
        let io = |e| Error::io(part.display(), e);
        if f.metadata().map_err(io)?.len() != p.offset {
            return Err(bad());
        }
        f.write_all(&data).map_err(io)?;
    }
    if end == p.size {
        let all = std::fs::read(&part).map_err(|e| Error::io(part.display(), e))?;
        if sha256_hex(&all) != p.sha256 {
            let _ = std::fs::remove_file(&part);
            return Err(bad());
        }
        std::fs::rename(&part, dir.join(&p.sha256)).map_err(|e| Error::io(part.display(), e))?;
    }
    Ok(())
}

/// 送來的檔案中與這台不同的
#[derive(Default)]
struct Files {
    /// 整個 `~/.uran/claude/` (有不同時)
    claude: Option<Vec<(String, Vec<u8>)>>,
    agents: Vec<(String, String)>,
    memory: Vec<(String, String)>,
    settings: Vec<(String, String)>,
}

/// 還缺的內容為 `Err`
fn files(home: &Home, m: &Manifest) -> Result<std::result::Result<Files, Vec<String>>> {
    let mut need = BTreeSet::new();
    let mut out = Files::default();
    let now: BTreeMap<String, Vec<u8>> = claude::read(home)?.into_iter().collect();
    let same = now.len() == m.claude.len()
        && m.claude
            .iter()
            .all(|(p, b)| now.get(p).is_some_and(|d| Blob::of(d) == *b));
    if !same {
        let have: BTreeMap<String, &Vec<u8>> = now.values().map(|d| (sha256_hex(d), d)).collect();
        let mut all = Vec::new();
        for (p, b) in &m.claude {
            match have.get(&b.sha256).map(|d| (*d).clone()).or_else(|| received(home, b)) {
                Some(d) => all.push((p.clone(), d)),
                None => {
                    need.insert(b.sha256.clone());
                }
            }
        }
        out.claude = Some(all);
    }
    let mut texts = |list: &BTreeMap<String, Blob>, read: &dyn Fn(&str) -> Option<String>| -> Result<Vec<_>> {
        let mut changed = Vec::new();
        for (n, b) in list {
            if read(n).is_some_and(|t| Blob::of(t.as_bytes()) == *b) {
                continue;
            }
            match received(home, b) {
                Some(d) => changed.push((
                    n.clone(),
                    String::from_utf8(d).map_err(|_| Error::new(format!("{n}: the file is not text")))?,
                )),
                None => {
                    need.insert(b.sha256.clone());
                }
            }
        }
        Ok(changed)
    };
    // 讀取時會建立資料夾：還沒有的先不建立，之後才改得了名
    let agent = |n: &str| home.path(claude::AGENTS_DIR).join(n).is_dir();
    let env = |n: &str| home.path(claude::ENVIRONMENTS_DIR).join(n).is_dir();
    out.agents = texts(&m.agents, &|n| {
        claude::read_agent_settings(home, agent(n).then_some(n)?).ok()
    })?;
    out.memory = texts(&m.memory, &|n| {
        claude::read_environment_memory(home, env(n).then_some(n)?).ok()
    })?;
    out.settings = texts(&m.settings, &|n| {
        env_claude::read_settings(home, env(n).then_some(n)?).ok()
    })?;
    Ok(if need.is_empty() {
        Ok(out)
    } else {
        Err(need.into_iter().take(MAX_NEED).collect())
    })
}

/// 名稱都在設定裡，路徑只有設定檔允許的
fn check_manifest(m: &Manifest) -> Result<()> {
    let bad = |what: &str| Err(Error::new(format!("follow: {what}")));
    // slot 由這台決定，沒有送來：檢查時先補上
    let mut c = m.config.clone();
    for n in m.config.environments.keys().filter(|n| *n != agents::DEFAULT_ENV) {
        let slot = agents::next_slot(&c.environments)?;
        c.environments.get_mut(n).expect("cloned").slot = slot;
    }
    c.check_savable()?;
    let lists = &m.config.package;
    let packages = [
        (uran_web_proto::Ecosystem::Npm, &lists.npm),
        (uran_web_proto::Ecosystem::Nuget, &lists.nuget),
        (uran_web_proto::Ecosystem::Pypi, &lists.pypi),
    ];
    if !assets::effective_allowlist(&m.config)
        .iter()
        .all(|d| uran_web_proto::parse_domain(d).is_ok_and(|(canon, _)| canon == *d))
    {
        return bad("the list of domains has an invalid entry");
    }
    if !packages
        .iter()
        .all(|(eco, l)| l.iter().all(|p| uran_web_proto::parse_package(*eco, p).is_ok()))
    {
        return bad("the list of packages has an invalid entry");
    }
    let envs: BTreeSet<String> = agents::environment_names(&m.config.environments).into_iter().collect();
    if !m.agents.keys().all(|a| m.config.agents.contains_key(a))
        || !m.memory.keys().chain(m.settings.keys()).all(|e| envs.contains(e))
    {
        return bad("a file belongs to an unknown agent or environment");
    }
    if !m
        .blobs()
        .all(|b| valid_sha(&b.sha256) && b.size <= claude::MAX_ASSET_BYTES)
        || m.claude.len() > claude::MAX_FILES + 2
        || m.blobs().map(|b| b.size).sum::<u64>() > claude::MAX_TOTAL_BYTES * 2
    {
        return bad("the files are too large");
    }
    if !m
        .renames
        .iter()
        .all(|r| agents::valid_name(&r.from) && agents::valid_name(&r.to))
    {
        return bad("invalid name");
    }
    Ok(())
}

// ---------------------------------------------------------------- 跟著的一方：套用

/// 送來的一次請求 (呼叫端已確認這把 key 就是跟著的電腦)
pub fn receive(ctx: &Context, key: &str, args: Value) -> OpResult {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let call: Call = serde_json::from_value(args).map_err(|_| "follow: fields or types do not match".to_string())?;
    if !valid_sha(&call.hash) || call.part.as_ref().is_some_and(|p| !valid_sha(&p.sha256)) {
        return Err("follow: invalid hash".into());
    }
    let answer = |a: Answer| serde_json::to_value(a).map_err(|e| e.to_string());
    if let Some(p) = &call.part {
        put(&ctx.home, &call.hash, p).map_err(safe)?;
        return answer(Answer::default());
    }
    let view = match apply(ctx, key, &call.hash) {
        Ok(Ok(view)) => view,
        Ok(Err(need)) => {
            return answer(Answer {
                need,
                view: FollowView::default(),
            });
        }
        Err(why) => FollowView {
            problem: Some(why),
            encrypted: Some(vault::encrypting(&ctx.home)),
            missing: Config::load_readonly(&ctx.home)
                .map(|c| missing(&ctx.home, &c, None))
                .unwrap_or_default(),
            ..Default::default()
        },
    };
    answer(Answer { need: Vec::new(), view })
}

fn safe(e: Error) -> String {
    terminal_safe(&e.0)
}

type Applying = std::result::Result<std::result::Result<FollowView, Vec<String>>, String>;

fn apply(ctx: &Context, key: &str, hash: &str) -> Applying {
    let home = &ctx.home;
    let applied: Applied = home::read_state(home, APPLIED).unwrap_or_default();
    let base = (applied.hash == hash)
        .then(|| read_json::<Manifest>(home, BASE))
        .flatten()
        .filter(|m| serde_json::to_vec(m).is_ok_and(|b| sha256_hex(&b) == hash));
    let Some(mut m) = base.or_else(|| incoming(home, hash)) else {
        return Ok(Err(vec![hash.into()]));
    };
    check_manifest(&m).map_err(safe)?;
    let later = Later::find(home, &m, applied.renames).map_err(safe)?;
    later.keep_names(&mut m);
    let changed_files = match applied.hash == hash && applied.files == stamp(home) {
        true => Files::default(),
        false => match files(home, &m).map_err(safe)? {
            Ok(f) => f,
            Err(need) => return Ok(Err(need)),
        },
    };

    let (guard, file_lock, mut cfg) = web::write_lock(ctx)?;
    let lock = (guard, file_lock);
    if cfg.host_access.follows.as_deref() != Some(key) {
        return Err("the settings here no longer follow this computer".into());
    }
    let name = cfg.host_access.names.get(key).cloned();
    let actor = format!("host:{}", name.as_deref().unwrap_or(key));
    let store = Store::open(home).map_err(web::internal)?;
    let audit = |op: &str, fields: Value| {
        let mut event = json!({"key": "follow", "op": op, "via": "host", "from": key, "hash": hash});
        if let (Value::Object(e), Value::Object(f)) = (&mut event, fields) {
            e.extend(f);
        }
        crate::audit::Audit::open_host(&home.root)
            .and_then(|a| a.try_record("settings_changed", event))
            .map_err(|_| "the audit log cannot be written, so the change was refused".to_string())
    };

    let mut known = known(home);
    let first = known.is_empty();
    if first {
        backup(home).map_err(safe)?;
        // 原本的清單換成送來的；只在這台的 Agent、Environment 留著
        let mut own = cfg.clone();
        // `uran start` 自動建立、沒有改過也沒有對話的那一個不留
        let mut auto = Config::default();
        super::agent::add_default_agent(&mut auto);
        let chats = store.chats(true, usize::MAX >> 1).map_err(web::internal)?;
        own.agents.retain(|n, a| {
            !m.config.agents.is_empty() && auto.agents.get(n) == Some(a) && !chats.iter().any(|c| c.agent == *n)
        });
        own.environments
            .retain(|n, _| n == agents::DEFAULT_ENV || m.config.environments.contains_key(n));
        known.push(own);
    }
    // 改名先做：之後才分得出哪些是刪除的
    let mut state = Applied {
        renames: if first {
            m.renames.last().map_or(0, |r| r.seq)
        } else {
            applied.renames
        },
        services: applied.services,
        ..Default::default()
    };
    if !first {
        for r in m.renames.iter().filter(|r| r.seq > applied.renames) {
            if later.seqs.contains(&r.seq) {
                continue;
            }
            rename(ctx, &mut cfg, &store, &mut known, r, &actor, &audit)?;
            write_json(home, KNOWN, &known).map_err(web::internal)?;
            // 有還沒改的時，下次從它開始再看一次 (改過的不會再改)
            if later.seqs.is_empty() {
                state.renames = r.seq;
            }
            state.services |= r.kind == Renamed::Environment;
            home::write_state(home, APPLIED, &state).map_err(web::internal)?;
        }
    }

    let token = secrets::is_set(home, "gitlab-bot-token").map_err(web::internal)?;
    let next = merge(&cfg, &m, &known, name.as_deref(), token).map_err(safe)?;
    next.check_saving().map_err(safe)?;
    let writes = changed_files.claude.is_some()
        || [&changed_files.agents, &changed_files.memory, &changed_files.settings]
            .iter()
            .any(|l| !l.is_empty());
    if !known.contains(&m.config) {
        known.push(m.config.clone());
        home::write_state(home, APPLIED, &state).map_err(web::internal)?;
        write_json(home, KNOWN, &known).map_err(web::internal)?;
    }
    if next != cfg || writes {
        // 先移走要暫停的機密檔案再存：中斷時不會顯示暫停卻還讀得到
        if let Err(why) = super::env_secret_files::move_paused_out(home, &next) {
            let _ = super::env_secret_files::sync(home, &cfg);
            return Err(safe(why));
        }
        audit(
            "apply",
            json!({"loosening": super::settings::loosening(&cfg, &next), "claude": writes}),
        )?;
        for (n, e) in &next.environments {
            if !cfg.environments.contains_key(n) && n != agents::DEFAULT_ENV {
                envs::check_no_stale_lock(home, n).map_err(safe)?;
                super::uploads::clear(home, e.slot).map_err(safe)?;
                super::env_secret_files::clear(home, e.slot).map_err(safe)?;
            }
        }
        // 憑證只給它原本的網址：移除、換網址或換信任的 CA 的都刪掉，之後同名的也拿不到
        let has = |c: &Config, u: &registry::Upstream| {
            let mut all = c.package.upstreams.all();
            let key = |x: &registry::Upstream| (x.name.clone(), x.url.clone(), x.ca.clone(), x.allow_http);
            all.any(|(_, o)| key(o) == key(u))
        };
        let old = cfg.package.upstreams.all().filter(|(_, u)| !has(&next, u));
        let new = next.package.upstreams.all().filter(|(_, u)| !has(&cfg, u));
        for (_, u) in old.chain(new) {
            secrets::unset(home, &registry::secret_name(&u.name)).map_err(web::internal)?;
        }
        state.services = true;
        home::write_state(home, APPLIED, &state).map_err(web::internal)?;
        write_files(home, &changed_files).map_err(safe)?;
        let old = std::mem::replace(&mut cfg, next);
        cfg.save(home).map_err(web::internal)?;
        for (env, e) in &old.environments {
            for s in e.secrets.keys() {
                let kept = cfg.environments.get(env).is_some_and(|n| n.secrets.contains_key(s));
                if !kept {
                    let _ = secrets::unset(home, &secrets::env_file(env, s));
                }
            }
        }
    }
    // 每一輪都整理：上次沒做完的補上
    let files = super::env_secret_files::sync(home, &cfg);

    // 送來過、現在沒有的：刪掉；還在用的下次再試
    let mut waiting: Vec<String> = later
        .names
        .iter()
        .map(|(from, to)| {
            format!("{from}: its files are in the VM, so it cannot be renamed to {to}; move them back first (uran agent {from} --files mac)")
        })
        .collect();
    let mut removed_any = false;
    let gone = |n: &String| known.iter().any(|k| k.agents.contains_key(n)) && !m.config.agents.contains_key(n);
    for n in cfg.agents.keys().filter(|n| gone(n)).cloned().collect::<Vec<_>>() {
        let removed = super::agent::check_removable(home, &cfg, &store, &n)
            .map_err(safe)
            .and_then(|()| {
                audit("remove", json!({"agent": n}))?;
                super::agent::remove_agent(home, &mut cfg, &store, &n, &actor).map_err(safe)
            });
        match removed {
            Ok(()) => removed_any = true,
            Err(why) => waiting.push(format!("{n}: {why}")),
        }
    }
    let gone = |n: &String| {
        known.iter().any(|k| k.environments.contains_key(n))
            && !m.config.environments.contains_key(n)
            && n != agents::DEFAULT_ENV
    };
    for n in cfg.environments.keys().filter(|n| gone(n)).cloned().collect::<Vec<_>>() {
        let c = web::fresh(ctx, cfg.clone());
        let removed = envs::check_removable(&c, &cfg, &store, &n)
            .map_err(safe)
            .and_then(|()| {
                audit("remove", json!({"environment": n}))?;
                let mut next = cfg.clone();
                let saved = envs::remove_environment(&c, &mut next, &n).and_then(|()| next.save(home));
                envs::finish_removal(home, &n);
                saved.map_err(safe)?;
                cfg = next;
                Ok(())
            });
        match removed {
            Ok(()) => removed_any = true,
            Err(why) => waiting.push(format!("{n}: {why}")),
        }
    }
    if state.services || removed_any {
        state.services = true;
        home::write_state(home, APPLIED, &state).map_err(web::internal)?;
        assets::write_build_dir(&home.build_dir(), &cfg, super::learn::portia_until(home)).map_err(web::internal)?;
        assets::write_claude_layers(&home.build_dir(), &cfg).map_err(safe)?;
        apply_services(&web::fresh(ctx, cfg.clone()))?;
        state.services = false;
    }

    let pending = components(&cfg, &m.config, &known);
    let done = waiting.is_empty() && pending.is_empty();
    // 還沒做完時，送來過的都留著：下次才知道要刪什麼
    if done && applied.hash != hash {
        write_json(home, BASE, &m).map_err(web::internal)?;
        write_json(home, KNOWN, &[&m.config]).map_err(web::internal)?;
        assets::remove_tree(&file(home, "parts")).map_err(web::internal)?;
    }
    if done {
        state.hash = hash.into();
    }
    state.files = stamp(home);
    // 沒有改變時每隔幾秒確認一次，不重寫
    if state != applied {
        home::write_state(home, APPLIED, &state).map_err(web::internal)?;
    }
    drop(lock);

    let mut view = FollowView {
        done,
        restart: daemon::restart_needed(home, &cfg),
        encrypted: Some(vault::encrypting(home)),
        waiting,
        missing: missing(home, &cfg, Some(&m)),
        extras: listed(extras_of(&cfg, &known)),
        kept: kept(&cfg, &m.config, &known),
        outside: match &m.uplink {
            Some(allow) => crate::uplink::outside(&cfg, &m.config, allow),
            None => Vec::new(),
        },
        working: crate::uplink::on(&cfg) && super::keep_awake::working(ctx).unwrap_or(false),
        problem: files.err().map(|why| format!("secret files: {}", safe(why))),
    };
    for (env, want) in pending {
        match install(ctx, &env, want) {
            None => view.waiting.push(format!("installing the components of {env}")),
            Some(why) => view.problem = Some(format!("components of {env}: {why}")),
        }
    }
    Ok(Ok(view))
}

/// 還不能照著做的改名：Agent 的檔案在這台的虛擬機。其他設定照常跟著
#[derive(Debug, Default)]
struct Later {
    /// [`Rename::seq`]
    seqs: BTreeSet<u64>,
    /// (這台的名稱, 新的名稱)
    names: Vec<(String, String)>,
}

impl Later {
    fn find(home: &Home, m: &Manifest, done: u64) -> Result<Self> {
        let (known, cfg) = (known(home), Config::load_readonly(home)?);
        let mut out = Self::default();
        for r in m.renames.iter().filter(|r| r.seq > done && r.kind == Renamed::Agent) {
            if let Some(l) = out.names.iter_mut().find(|l| l.1 == r.from) {
                l.1.clone_from(&r.to);
                out.seqs.insert(r.seq);
                continue;
            }
            let Some(a) = cfg.agents.get(&r.from) else { continue };
            let ours = known.iter().any(|k| k.agents.contains_key(&r.from)) && !cfg.agents.contains_key(&r.to);
            if ours && (a.files == Place::Vm || super::vm_files::is_placed(home, &r.from)?) {
                out.names.push((r.from.clone(), r.to.clone()));
                out.seqs.insert(r.seq);
            }
        }
        Ok(out)
    }

    /// 送來的設定與檔案先用這台的名稱
    fn keep_names(&self, m: &mut Manifest) {
        for (from, to) in &self.names {
            if let Some(b) = m.agents.remove(to) {
                m.agents.insert(from.clone(), b);
            }
            let Some(a) = m.config.agents.remove(to) else {
                continue;
            };
            m.config.agents.insert(from.clone(), a);
            let names = m
                .config
                .agents
                .values_mut()
                .flat_map(|a| a.coordinates.iter_mut().chain(a.handoff_to.iter_mut()));
            for n in names.filter(|n| *n == to) {
                n.clone_from(from);
            }
        }
    }
}

/// 一次改名。改不了時停在這裡：先套用後面的會變成刪掉再新增
fn rename(
    ctx: &Context,
    cfg: &mut Config,
    store: &Store,
    known: &mut [Config],
    r: &Rename,
    actor: &str,
    audit: &dyn Fn(&str, Value) -> std::result::Result<(), String>,
) -> std::result::Result<(), String> {
    let home = &ctx.home;
    let (from, to) = (r.from.as_str(), r.to.as_str());
    let why = |e: Error| format!("cannot rename {from} to {to} yet: {}", safe(e));
    match r.kind {
        Renamed::Agent => {
            // 送來過的才照著改；這台自己的同名 Agent 不動
            if known.iter().any(|k| k.agents.contains_key(from))
                && cfg.agents.contains_key(from)
                && !cfg.agents.contains_key(to)
            {
                super::agent::check_renamable(home, cfg, store, from, to).map_err(why)?;
                audit("rename", json!({"agent": from, "value": to}))?;
                super::agent::rename_agent(home, cfg, store, from, to, actor).map_err(why)?;
            }
            for k in known {
                if let Some(a) = k.agents.remove(from) {
                    k.agents.insert(to.into(), a);
                }
            }
        }
        Renamed::Environment => {
            if known.iter().any(|k| k.environments.contains_key(from))
                && cfg.environments.contains_key(from)
                && !cfg.environments.contains_key(to)
            {
                let c = web::fresh(ctx, cfg.clone());
                envs::check_rename_names(cfg, from, to).map_err(why)?;
                let mut next = cfg.clone();
                audit("rename", json!({"environment": from, "value": to}))?;
                envs::rename_environment(&c, &mut next, store, from, to).map_err(why)?;
                if let Err(e) = next.save(home) {
                    envs::revert_rename(home, from, to);
                    return Err(why(e));
                }
                *cfg = next;
                envs::finish_rename(home, store, from, to);
            }
            for k in known {
                if let Some(e) = k.environments.remove(from) {
                    k.environments.insert(to.into(), e);
                }
            }
        }
    }
    Ok(())
}

fn write_files(home: &Home, f: &Files) -> Result<()> {
    if let Some(new) = &f.claude {
        claude::ensure(home)?;
        claude::replace(home, new)?;
    }
    for (n, t) in &f.agents {
        claude::ensure_agent_settings(home, n)?;
        claude::write_agent_settings(home, n, t)?;
    }
    for (n, t) in &f.memory {
        claude::ensure_environment_memory(home, n)?;
        claude::write_environment_memory(home, n, t)?;
    }
    for (n, t) in &f.settings {
        claude::ensure_environment_memory(home, n)?;
        env_claude::write_settings(home, n, t)?;
    }
    Ok(())
}

/// 開始跟著之前的設定與檔案，留一份在 `state/follow/before/`；之前的備份改名為 `before-<編號>/`
fn backup(home: &Home) -> Result<()> {
    fn copy(from: &Path, to: &Path, depth: usize) -> Result<()> {
        let io = |e| Error::io(from.display(), e);
        let Ok(m) = std::fs::symlink_metadata(from) else {
            return Ok(());
        };
        if m.is_file() {
            return home::write_atomic(to, &std::fs::read(from).map_err(io)?);
        }
        if m.is_dir() && depth < claude::MAX_SOURCE_DEPTH {
            home::ensure_private_dir(to)?;
            for e in std::fs::read_dir(from).map_err(io)?.flatten() {
                copy(&e.path(), &to.join(e.file_name()), depth + 1)?;
            }
        }
        Ok(())
    }
    let last = file(home, BEFORE);
    if std::fs::symlink_metadata(&last).is_ok() {
        let free = (1u32..)
            .map(|n| file(home, &format!("{BEFORE}-{n}")))
            .find(|p| std::fs::symlink_metadata(p).is_err())
            .expect("some number is free");
        std::fs::rename(&last, &free).map_err(|e| Error::io(last.display(), e))?;
    }
    let to = home::create_dirs_nofollow(&home.root, &Path::new(DIR).join(BEFORE))?;
    for n in [
        home::SETTINGS,
        claude::DIR,
        claude::AGENTS_DIR,
        claude::ENVIRONMENTS_DIR,
    ] {
        copy(&home.path(n), &to.join(n), 0)?;
    }
    Ok(())
}

/// 重建白名單改變的 egress 與 portia。缺少 registry 的憑證時不動 portia (它會拒絕啟動)
fn apply_services(ctx: &Context) -> std::result::Result<(), String> {
    let missing = assets::write_registry_credentials(&ctx.home, &ctx.cfg).map_err(safe)?;
    if ctx.engine.get().is_none() {
        return Ok(());
    }
    let run = || -> Result<()> {
        services::apply(ctx, crate::cli::Service::Egress)?;
        if missing.is_empty() {
            services::apply(ctx, crate::cli::Service::Portia)?;
        }
        Ok(())
    };
    run().map_err(|e| {
        dlog!("follow: {}", safe(e));
        "saved, but restarting egress or portia failed (details in `uran logs daemon` there)".to_string()
    })
}

/// 開始安裝；進行中為 `None`，失敗為原因 (過 [`COMPONENT_RETRY`] 再試)
fn install(ctx: &Context, env: &str, want: Vec<String>) -> Option<String> {
    static TRIED: Mutex<BTreeMap<String, Instant>> = Mutex::new(BTreeMap::new());
    let mut tried = TRIED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(job) = env_components::job(env) {
        let why = job.error?;
        let recent = tried.get(env).is_some_and(|t| t.elapsed() < COMPONENT_RETRY);
        if job.components == want && recent {
            return Some(why);
        }
    }
    tried.insert(env.to_string(), Instant::now());
    let (name, list) = (env.to_string(), want.clone());
    env_components::spawn(ctx, env, want, move |ctx| {
        env_components::set_components(
            ctx,
            &name,
            |_| Ok(list),
            env_components::Options::default(),
            json!({"via": "host"}),
            || Ok(Config::load_readonly(&ctx.home)?.host_access.follows.is_some()),
        )?;
        Ok(())
    });
    None
}

fn missing(home: &Home, cfg: &Config, m: Option<&Manifest>) -> Vec<FollowMissing> {
    let unset = |file: &str| !secrets::is_set(home, file).unwrap_or(false);
    let mut out = Vec::new();
    for (env, e) in &cfg.environments {
        for name in e.secrets.keys().filter(|n| unset(&secrets::env_file(env, n))) {
            out.push(FollowMissing {
                kind: MissingKind::EnvSecret,
                environment: Some(env.clone()),
                name: name.clone(),
            });
        }
    }
    for (env, e) in &cfg.environments {
        for name in super::env_secret_files::missing(home, e) {
            out.push(FollowMissing {
                kind: MissingKind::EnvSecretFile,
                environment: Some(env.clone()),
                name,
            });
        }
    }
    let item = |kind, name: String| FollowMissing {
        kind,
        environment: None,
        name,
    };
    let registries: BTreeSet<String> = policy::registry_secrets(cfg).into_iter().map(|(s, _)| s).collect();
    out.extend(
        registries
            .into_iter()
            .filter(|s| unset(s))
            .map(|s| item(MissingKind::Registry, s)),
    );
    if let Some(m) = m {
        out.extend(
            m.ssh
                .iter()
                .filter(|n| !cfg.ssh.contains_key(*n))
                .map(|n| FollowMissing {
                    kind: MissingKind::Ssh,
                    environment: m.ssh_env.get(n).cloned(),
                    name: n.clone(),
                }),
        );
    }
    out
}

fn listed(extras: Vec<(Option<String>, ExtraKind, String)>) -> Vec<FollowExtra> {
    extras
        .into_iter()
        .map(|(env, kind, value)| FollowExtra {
            environment: env.and_then(|e| uran_web_proto::agents::Name::parse(&e).ok()),
            kind,
            value,
        })
        .collect()
}

/// 只在這台的 Agent 與 Environment
fn kept(cfg: &Config, theirs: &Config, known: &[Config]) -> Vec<String> {
    let agents = cfg
        .agents
        .keys()
        .filter(|n| !theirs.agents.contains_key(*n) && !known.iter().any(|k| k.agents.contains_key(*n)));
    let envs = cfg.environments.keys().filter(|n| {
        *n != agents::DEFAULT_ENV
            && !theirs.environments.contains_key(*n)
            && !known.iter().any(|k| k.environments.contains_key(*n))
    });
    agents
        .chain(envs)
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

// ---------------------------------------------------------------- 跟著的一方：這台不能自己改

/// 跟著的那台電腦的名稱；沒有跟著為 `None`，沒有取名為空字串
pub fn leader(cfg: &Config) -> Option<String> {
    let key = cfg.host_access.follows.as_ref().filter(|_| cfg.host_access.enabled)?;
    Some(cfg.host_access.names.get(key).cloned().unwrap_or_default())
}

/// 這台的設定跟著別台時的說明
pub fn refusal(cfg: &Config) -> Option<String> {
    let who = match leader(cfg)? {
        n if n.is_empty() => "another computer".to_string(),
        n => n,
    };
    Some(format!("the settings here follow {who}; change them there"))
}

/// `gitlab` 整段是這台自己的 ([`merge`]：這台的 token 屬於另一個 GitLab)
fn own_gitlab(home: &Home, cfg: &Config) -> bool {
    !cfg.gitlab.url.is_empty()
        && known(home).last().is_some_and(|k| k.gitlab.url != cfg.gitlab.url)
        && secrets::is_set(home, "gitlab-bot-token").unwrap_or(false)
}

/// 這個 key 在這台可以改
fn may_set(home: &Home, cfg: &Config, key: &str) -> bool {
    uran_web_proto::wire::own_key(key) || (key.starts_with("gitlab.") && own_gitlab(home, cfg))
}

/// 這台另外允許的
fn own_extras(home: &Home, cfg: &Config) -> Vec<(Option<String>, ExtraKind, String)> {
    extras_of(cfg, &known(home))
}

/// WebUI (含別台送來的) 的操作：改的是跟著的設定時拒絕。移除這台另外允許的可以
pub fn guard(home: &Home, op: &Op) -> std::result::Result<(), String> {
    if !op.followed() {
        return Ok(());
    }
    let cfg = Config::load_readonly(home).map_err(web::internal)?;
    let Some(why) = refusal(&cfg) else { return Ok(()) };
    let extra = |env: Option<&str>, kind: ExtraKind, v: &str| {
        own_extras(home, &cfg)
            .iter()
            .any(|(e, k, x)| e.as_deref() == env && *k == kind && x == v)
    };
    let ok = match op {
        Op::NetworkRemove(d) => extra(None, ExtraKind::Domain, &d.domain),
        Op::PackagesRemove(p) => p.packages.iter().all(|x| {
            let kind = match x.ecosystem {
                uran_web_proto::Ecosystem::Npm => ExtraKind::Npm,
                uran_web_proto::Ecosystem::Nuget => ExtraKind::Nuget,
                uran_web_proto::Ecosystem::Pypi => ExtraKind::Pypi,
            };
            extra(None, kind, &x.name)
        }),
        Op::ForwardStop(f) => {
            let env = f.environment.as_ref().map(|e| e.as_str());
            match &f.https {
                // HTTPS 轉送以名稱辨識
                Some(h) => own_extras(home, &cfg).iter().any(|(e, k, x)| {
                    e.as_deref() == env
                        && *k == ExtraKind::Forward
                        && PermanentForward::parse(x).is_ok_and(|p| p.host() == Some(h.as_str()))
                }),
                None => extra(env, ExtraKind::Forward, &f.port.to_string()),
            }
        }
        Op::ConfigSet(a) => a.changes.iter().all(|c| may_set(home, &cfg, c.key.as_str())),
        _ => false,
    };
    if ok { Ok(()) } else { Err(why) }
}

/// 終端機的指令：改的是跟著的設定時拒絕。移除這台另外允許的、設定 Secret 與 SSH 金鑰可以
pub fn guard_cli(ctx: &Context, cmd: &crate::cli::Command) -> Result<()> {
    use crate::cli::{
        ClaudeCmd, Command, ConfigCmd, DbCmd, EnvClaudeCmd, EnvCmd, EnvComponentsCmd, EnvMcpCmd, EnvSecretCmd,
        EnvSecretFileCmd, NetworkCmd, PackageCmd, PermissionCmd, ScanCmd, UpstreamCmd,
    };
    let Some(why) = refusal(&ctx.cfg) else { return Ok(()) };
    let extra = |kind: ExtraKind, v: &str| {
        own_extras(&ctx.home, &ctx.cfg)
            .iter()
            .any(|(e, k, x)| e.is_none() && *k == kind && x == v)
    };
    let changes = match cmd {
        Command::Agent {
            shell,
            args,
            edit_claude,
            remove,
            rename,
            remote,
            model,
            permission_mode,
            coordinate,
            modes,
            thread_depth,
            effort,
            parallel,
            subagent_model,
            compact,
            pending_approvals,
            pending_per_action,
            ..
        } => {
            let runs = *shell || *remote || !args.is_empty();
            let sets = model.is_some()
                || permission_mode.is_some()
                || coordinate.is_some()
                || modes.is_some()
                || thread_depth.is_some()
                || effort.is_some()
                || parallel.is_some()
                || subagent_model.is_some()
                || compact.is_some()
                || pending_approvals.is_some()
                || pending_per_action.is_some();
            !runs && (*edit_claude || *remove || rename.is_some() || sets)
        }
        // 已列出的可以填值；新的名稱是設定
        Command::Env {
            cmd: EnvCmd::Secret(EnvSecretCmd::Set { env, name, .. }),
        } => !agents::environment(&ctx.cfg.environments, env).is_some_and(|e| e.secrets.contains_key(name)),
        Command::Env {
            cmd:
                EnvCmd::SecretFile(EnvSecretFileCmd::Set {
                    env,
                    name,
                    about,
                    mask,
                    plain,
                    ..
                }),
        } => {
            about.is_some()
                || !mask.is_empty()
                || !plain.is_empty()
                || !agents::environment(&ctx.cfg.environments, env).is_some_and(|e| e.secret_files.contains_key(name))
        }
        Command::Env { cmd } => !matches!(
            cmd,
            EnvCmd::List
                | EnvCmd::Secret(EnvSecretCmd::List { .. })
                | EnvCmd::SecretFile(EnvSecretFileCmd::List { .. })
                | EnvCmd::Mcp(EnvMcpCmd::List { .. })
                | EnvCmd::Components {
                    cmd: EnvComponentsCmd::List { .. } | EnvComponentsCmd::Update { .. },
                    ..
                }
                | EnvCmd::Claude {
                    cmd: EnvClaudeCmd::Show | EnvClaudeCmd::Stop,
                    ..
                }
        ),
        Command::Network { cmd } => match cmd {
            NetworkCmd::List => false,
            NetworkCmd::Remove { domain } => !extra(ExtraKind::Domain, &domain.trim().to_ascii_lowercase()),
            _ => true,
        },
        Command::Package { cmd } => match cmd {
            PackageCmd::List | PackageCmd::Upstream { cmd: UpstreamCmd::List } => false,
            PackageCmd::Remove { ecosystem, name } => {
                let kind = match ecosystem {
                    crate::cli::Ecosystem::Npm => ExtraKind::Npm,
                    crate::cli::Ecosystem::Nuget => ExtraKind::Nuget,
                    crate::cli::Ecosystem::Pypi => ExtraKind::Pypi,
                };
                !extra(kind, name)
            }
            _ => true,
        },
        Command::Permission { cmd } => !matches!(cmd, PermissionCmd::List),
        Command::Scan { cmd } => !matches!(cmd, ScanCmd::List | ScanCmd::Try { .. }),
        Command::Config { cmd } => match cmd {
            ConfigCmd::Get { .. } | ConfigCmd::Migrate { .. } => false,
            ConfigCmd::Set { key, .. } | ConfigCmd::Unset { key, .. } => !may_set(&ctx.home, &ctx.cfg, key),
            ConfigCmd::Edit { .. } => true,
        },
        Command::Claude { cmd } => !matches!(cmd, ClaudeCmd::List),
        Command::Db { cmd } => matches!(cmd, DbCmd::Enable | DbCmd::Disable),
        _ => false,
    };
    if changes { Err(Error::new(why)) } else { Ok(()) }
}

/// `follow.drop`：移除這台另外允許的一項
pub(super) fn drop_extra(ctx: &Context, actor: &uran_web_proto::Username, a: &FollowExtra) -> OpResult {
    let env = a.environment.as_ref().map(|e| e.as_str());
    let (_g, _lock, mut cfg) = web::write_lock(ctx)?;
    if !own_extras(&ctx.home, &cfg)
        .iter()
        .any(|(e, k, v)| e.as_deref() == env && *k == a.kind && *v == a.value)
    {
        return Err("this is no longer allowed only here".into());
    }
    web::audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        json!({"key": "follow", "op": "drop", "environment": env, "kind": a.kind, "value": a.value}),
    )?;
    let mut l = list(&cfg, env, a.kind);
    l.retain(|v| *v != a.value);
    if env.is_none()
        && let Some(p) = paused_list(&mut cfg, a.kind)
    {
        p.retain(|v| *v != a.value);
    }
    set_list(&mut cfg, env, a.kind, l);
    super::web_agents::save_config(ctx, cfg, a.kind != ExtraKind::Component)?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::agents::{AgentEntry as AgentConfig, EnvironmentConfig};
    use crate::hosts::Host;

    const KEY: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    /// `here` 被跟著，`there` 跟著它
    struct World {
        _tmp: tempfile::TempDir,
        here: Home,
        there: Home,
        progress: Progress,
        /// 送出的次數
        sent: Cell<usize>,
    }

    fn agent(env: &str) -> AgentConfig {
        AgentConfig {
            environment: env.into(),
            ..Default::default()
        }
    }

    fn environment(slot: u32) -> EnvironmentConfig {
        EnvironmentConfig {
            slot,
            ..Default::default()
        }
    }

    impl World {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let open = |n: &str| Home::open_at(&tmp.path().join(n)).unwrap();
            let (here, there) = (open("here"), open("there"));
            let mut c = Config::default();
            let host = Host {
                directs: Vec::new(),
                servers: Vec::new(),
                memory: Default::default(),
                destination: "me@vm:22".into(),
                host_key: crate::ssh::public_key(&crate::ssh::generate("vm").unwrap()).unwrap(),
                egress: None,
            };
            c.hosts.insert("vm".into(), host);
            c.agents.insert("web".into(), agent("default"));
            c.save(&here).unwrap();
            let mut c = Config::default();
            c.host_access.enabled = true;
            c.host_access.follows = Some(KEY.into());
            c.host_access.names.insert(KEY.into(), "mac".into());
            c.save(&there).unwrap();
            Self {
                _tmp: tmp,
                here,
                there,
                progress: Progress::default(),
                sent: Cell::new(0),
            }
        }

        fn change(&self, home: &Home, f: impl FnOnce(&mut Config)) {
            let mut c = Config::load(home).unwrap();
            f(&mut c);
            c.save(home).unwrap();
        }

        fn here(&self, f: impl FnOnce(&mut Config)) {
            self.change(&self.here, f);
        }

        fn there(&self, f: impl FnOnce(&mut Config)) {
            self.change(&self.there, f);
        }

        fn cfg(&self) -> Config {
            Config::load(&self.there).unwrap()
        }

        fn ctx(&self) -> Context {
            Context::for_test(self.there.clone(), self.cfg())
        }

        fn try_sync(&mut self) -> std::result::Result<Option<FollowView>, String> {
            let ctx = self.ctx();
            let send = |v| {
                self.sent.set(self.sent.get() + 1);
                receive(&ctx, KEY, v)
            };
            self.progress.round(&self.here, "vm", &send)
        }

        fn sync(&mut self) -> FollowView {
            self.progress = Progress::default();
            self.try_sync().unwrap().unwrap()
        }
    }

    /// 各台自己的清理間隔：不送出，也不被換掉
    #[test]
    fn cleanup_stays_on_each_computer() {
        let (mut mine, mut theirs) = (Config::default(), Config::default());
        mine.cleanup.package_cache_days = 0;
        theirs.cleanup.package_cache_days = 9;
        assert_eq!(shared(&theirs).cleanup, Config::default().cleanup);
        let m = Manifest {
            config: theirs,
            claude: BTreeMap::new(),
            agents: BTreeMap::new(),
            memory: BTreeMap::new(),
            settings: BTreeMap::new(),
            ssh: Vec::new(),
            ssh_env: BTreeMap::new(),
            renames: Vec::new(),
            directs: Vec::new(),
            uplink: None,
        };
        assert_eq!(merge(&mine, &m, &[], None, false).unwrap().cleanup, mine.cleanup);
    }

    #[test]
    fn settings_and_files_follow_but_machine_settings_and_secrets_stay() {
        let mut w = World::new();
        claude::ensure(&w.here).unwrap();
        home::write_in_place(&claude::dir(&w.here).join(claude::MEMORY), b"# from here\n").unwrap();
        w.here(|c| {
            c.environments.insert("lab".into(), environment(1));
            c.agents.insert("ops".into(), agent("lab"));
            c.agent.image_max_age_days = 77;
            c.agent.memory = "9g".into();
            c.package.npm = vec!["left-pad".into()];
            c.web.port = 4000;
            c.web.chat_minutes = 33;
            c.environments
                .get_mut("lab")
                .unwrap()
                .secrets
                .insert("TOKEN".into(), "for tests".into());
        });
        secrets::set(&w.here, &secrets::env_file("lab", "TOKEN"), "s3cret-value").unwrap();
        w.there(|c| {
            c.agent.memory = "2g".into();
            c.agents.insert("only-there".into(), agent("default"));
            c.package.npm = vec!["old".into()];
        });
        let v = w.sync();
        assert!(v.done, "{v:?}");
        assert_eq!(v.kept, ["only-there"]);
        assert_eq!(v.missing.len(), 1);
        assert_eq!(
            (v.missing[0].kind, v.missing[0].name.as_str()),
            (MissingKind::EnvSecret, "TOKEN")
        );
        let c = w.cfg();
        assert_eq!(c.agent.image_max_age_days, 77);
        assert_eq!(c.agent.memory, "2g");
        assert_eq!((c.web.port, c.web.chat_minutes), (Config::default().web.port, 33));
        // 原本的清單換掉，而且不當成另外允許的
        assert_eq!(c.package.npm, ["left-pad"]);
        assert!(v.extras.is_empty(), "{v:?}");
        assert_eq!(c.agents["ops"].environment, "lab");
        assert!(c.hosts.is_empty() && c.host_access.follows.is_some());
        let text = std::fs::read(claude::dir(&w.there).join(claude::MEMORY)).unwrap();
        assert_eq!(text, b"# from here\n");
        // 秘密沒有送過去
        for f in walk(&w.there.root) {
            let data = std::fs::read(&f).unwrap();
            assert!(
                !String::from_utf8_lossy(&data).contains("s3cret-value"),
                "{}",
                f.display()
            );
        }
        // 原本的留了一份
        let old = std::fs::read_to_string(w.there.path("state/follow/before/settings.toml")).unwrap();
        assert!(old.contains("only-there") && old.contains("\"old\""), "{old}");

        // 沒有改變：間隔內不送；再問一次時只有一個請求
        assert_eq!(w.try_sync().unwrap(), None);
        w.sent.set(0);
        w.sync();
        assert_eq!(w.sent.get(), 1);
    }

    /// 對外網路經 manager：開關與只給它的由 manager 決定；它自己多出來的列為連不到；不跟著時不留
    #[test]
    fn the_way_out_is_decided_by_the_manager() {
        let mut w = World::new();
        w.there(|c| c.host_access.uplink = true);
        assert!(w.sync().outside.is_empty());
        assert!(!w.cfg().host_access.uplink, "it cannot turn it on by itself");
        w.here(|c| {
            c.network = Some(vec!["example.com".into()]);
            c.hosts.get_mut("vm").unwrap().egress = Some(crate::uplink::HostEgress {
                slot: 7,
                allow: vec!["git.lan:22".into()],
            });
        });
        w.sync();
        assert!(w.cfg().host_access.uplink);
        w.there(|c| {
            let list = c.network.as_mut().unwrap();
            list.extend(["git.lan:22".into(), "only.there".into()]);
        });
        assert_eq!(w.sync().outside, ["only.there"]);
        w.here(|c| c.hosts.get_mut("vm").unwrap().egress = None);
        assert!(w.sync().outside.is_empty());
        assert!(!w.cfg().host_access.uplink);
    }

    fn walk(p: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(p).unwrap().flatten() {
            match e.file_type().unwrap() {
                t if t.is_dir() => out.extend(walk(&e.path())),
                t if t.is_file() => out.push(e.path()),
                _ => {}
            }
        }
        out
    }

    /// 核准那裡的 Agent 時加入的留著，可以移除；清單移除的跟著移除
    #[test]
    fn what_was_allowed_only_there_stays_until_it_is_removed() {
        let mut w = World::new();
        w.here(|c| c.package.npm = vec!["a".into(), "b".into()]);
        w.sync();
        w.there(|c| c.package.npm.push("extra".into()));
        w.here(|c| c.package.npm = vec!["a".into()]);
        let v = w.sync();
        assert_eq!(w.cfg().package.npm, ["a", "extra"]);
        assert_eq!(v.extras.len(), 1);
        // 清單裡的不能在那裡移除，另外允許的可以
        let mut x = v.extras[0].clone();
        let actor = uran_web_proto::Username::parse("uran").unwrap();
        x.value = "a".into();
        assert!(drop_extra(&w.ctx(), &actor, &x).is_err());
        drop_extra(&w.ctx(), &actor, &v.extras[0]).unwrap();
        assert_eq!(w.cfg().package.npm, ["a"]);
        assert!(w.sync().extras.is_empty());
        // 之後才加進清單的不再算另外允許的
        w.there(|c| c.package.npm.push("late".into()));
        w.here(|c| c.package.npm.push("late".into()));
        assert!(w.sync().extras.is_empty());
        w.here(|c| c.package.npm = vec!["a".into()]);
        w.sync();
        assert_eq!(w.cfg().package.npm, ["a"]);
    }

    /// 暫停跟著清單：清單暫停的那裡也暫停 (機密檔案一併移走)；只在那裡允許的，暫停狀態留著，移除時清掉
    #[test]
    fn pauses_follow_the_list() {
        let mut w = World::new();
        w.here(|c| {
            c.package.npm = vec!["a".into(), "b".into()];
            let e = c.environments.entry("lab".into()).or_insert_with(|| environment(1));
            e.secrets.insert("TOKEN".into(), String::new());
            e.secret_files.insert("app.env".into(), Default::default());
        });
        w.sync();
        let slot = w.cfg().environments["lab"].slot;
        let at = |w: &World, d: String| w.there.path(crate::home::SECRET_FILES).join(d).join("app.env");
        let (mounted, aside) = (at(&w, slot.to_string()), at(&w, format!("{slot}.paused")));
        crate::commands::env_secret_files::ensure_dirs(&w.there, &w.cfg()).unwrap();
        home::write_atomic(&mounted, b"DB_PASSWORD=hunter2-hunter2\n").unwrap();
        w.there(|c| {
            c.package.npm.push("extra".into());
            c.package.npm_paused = vec!["extra".into()];
        });
        w.here(|c| {
            c.package.npm_paused = vec!["b".into()];
            let e = c.environments.get_mut("lab").unwrap();
            e.secrets_paused.insert("TOKEN".into());
            e.secret_files.get_mut("app.env").unwrap().paused = true;
        });
        let v = w.sync();
        let cfg = w.cfg();
        assert_eq!(cfg.package.npm, ["a", "b", "extra"]);
        assert_eq!(cfg.package.npm_paused, ["b", "extra"]);
        assert!(cfg.environments["lab"].secrets_paused.contains("TOKEN"));
        assert!(!mounted.exists() && aside.exists());
        // 上次存了設定、沒搬完：設定沒有再變也補上
        std::fs::rename(&aside, &mounted).unwrap();
        assert!(w.sync().problem.is_none());
        assert!(!mounted.exists() && aside.exists());
        // 搬不動時不存成暫停：不會顯示暫停卻還讀得到
        let paused = |w: &World| w.cfg().environments["lab"].secret_files["app.env"].paused;
        let file = |w: &World, paused: bool| {
            w.here(|c| {
                let e = c.environments.get_mut("lab").unwrap();
                e.secret_files.get_mut("app.env").unwrap().paused = paused;
            });
        };
        file(&w, false);
        w.sync();
        assert!(mounted.exists() && !paused(&w));
        let dir = aside.parent().unwrap();
        let _ = std::fs::remove_dir(dir);
        std::os::unix::fs::symlink(w.there.path("."), dir).unwrap();
        file(&w, true);
        assert!(w.sync().problem.is_some());
        assert!(mounted.exists() && !paused(&w));
        let _ = std::fs::remove_file(dir);
        w.sync();
        assert!(!mounted.exists() && aside.exists() && paused(&w));
        let actor = uran_web_proto::Username::parse("uran").unwrap();
        drop_extra(&w.ctx(), &actor, &v.extras[0]).unwrap();
        assert_eq!(w.cfg().package.npm_paused, ["b"]);
        w.here(|c| {
            c.package.npm_paused.clear();
            let e = c.environments.get_mut("lab").unwrap();
            e.secrets_paused.clear();
            e.secret_files.get_mut("app.env").unwrap().paused = false;
        });
        w.sync();
        assert!(w.cfg().package.npm_paused.is_empty());
        assert!(mounted.exists() && !aside.exists());
    }

    /// 功能的開關、MCP Server 與永久轉送跟著；HTTPS 轉送的 port 每台自己的
    #[test]
    fn features_mcp_servers_and_https_forwards_follow() {
        let mut w = World::new();
        let https = |port: u16, name: &str| PermanentForward::new(port, Some(name));
        w.here(|c| {
            (c.lobby.enabled, c.lobby.mentions) = (true, 3);
            c.sca.license_agpl = "ask".into();
            c.web.dev_port = 1790;
            let e = c.environments.entry("lab".into()).or_insert_with(|| environment(1));
            e.forwards = vec![5173.into(), https(5173, "app")];
            let server = uran_web_proto::mcp_servers::McpServer {
                url: "https://mcp.example.com/mcp".into(),
                secret: Some("TOKEN".into()),
            };
            e.mcp.insert("docs".into(), server);
            e.secrets.insert("TOKEN".into(), "for docs".into());
            c.agents.insert("ops".into(), agent("lab"));
            c.agents.get_mut("ops").unwrap().mcp = vec!["docs".into()];
        });
        let v = w.sync();
        assert!(v.done && v.extras.is_empty(), "{v:?}");
        let c = w.cfg();
        assert_eq!((c.lobby.enabled, c.lobby.mentions), (true, 3));
        assert_eq!(c.sca.license_agpl, "ask");
        assert_eq!(c.web.dev_port, Config::default().web.dev_port);
        assert_eq!(c.agents["ops"].mcp, ["docs"]);
        assert_eq!(c.environments["lab"].mcp.len(), 1);
        assert_eq!(c.environments["lab"].forwards, [5173.into(), https(5173, "app")]);
        // 引用的 secret 列為缺少的
        assert_eq!(v.missing[0].name.as_str(), "TOKEN");

        // 核准那裡的 Agent 時加入的留著；名稱或 port 已由送來的使用時不留
        w.there(|c| {
            let e = c.environments.get_mut("lab").unwrap();
            e.forwards
                .extend([https(3000, "api"), https(3000, "docs"), 4000.into()]);
        });
        w.here(|c| {
            let e = c.environments.entry("default".into()).or_default();
            e.forwards = vec![4000.into(), https(9000, "docs")];
        });
        let v = w.sync();
        let extras: Vec<&str> = v.extras.iter().map(|x| x.value.as_str()).collect();
        assert_eq!(extras, ["api=3000"]);
        assert_eq!(
            w.cfg().environments["lab"].forwards,
            [5173.into(), https(5173, "app"), https(3000, "api")]
        );
    }

    #[test]
    fn renames_and_removals_follow() {
        let mut w = World::new();
        w.here(|c| {
            c.environments.insert("lab".into(), environment(1));
            c.agents.insert("ops".into(), agent("lab"));
        });
        let v = w.sync();
        assert!(v.done, "{v:?}");
        let store = Store::open(&w.there).unwrap();
        let task = store.add("t", "", "user").unwrap();
        // 改名：那裡的資料跟著改，不是刪掉再新增
        let mut c = Config::load(&w.here).unwrap();
        let s = Store::open(&w.here).unwrap();
        super::super::agent::rename_agent(&w.here, &mut c, &s, "ops", "ops2", "user").unwrap();
        std::fs::write(w.there.path("agents/ops/mark"), "x").unwrap();
        let v = w.sync();
        assert!(v.done, "{v:?}");
        assert!(w.there.path("agents/ops2/mark").exists());
        assert!(!w.cfg().agents.contains_key("ops"));
        // 還有任務時不刪除，做完才刪
        store.claim(task, "ops2").unwrap();
        w.here(|c| {
            c.agents.remove("ops2");
            c.environments.remove("lab");
        });
        let v = w.sync();
        assert!(!v.done && v.waiting.iter().any(|x| x.starts_with("ops2:")), "{v:?}");
        assert!(w.cfg().agents.contains_key("ops2"));
        store.cancel(task).unwrap();
        let v = w.sync();
        // 測試沒有容器引擎，不能確認容器已停：Environment 不刪除，下次再試
        assert!(
            !v.done && v.waiting.len() == 1 && v.waiting[0].starts_with("lab:"),
            "{v:?}"
        );
        let c = w.cfg();
        assert!(!c.agents.contains_key("ops2") && c.environments.contains_key("lab"));
        assert!(c.agents.contains_key("web"));
    }

    /// 檔案在這台的虛擬機的 Agent 還不能改名：先沿用舊名稱並說明，其他設定照常跟著；搬回來之後補上改名
    #[test]
    fn renames_of_agents_in_the_vm_wait_without_stopping_the_rest() {
        let mut w = World::new();
        w.here(|c| {
            c.agents.insert("ops".into(), agent("default"));
            let mut lead = agent("default");
            lead.handoff_to = vec!["ops".into()];
            c.agents.insert("lead".into(), lead);
        });
        assert!(w.sync().done);
        let mut s = crate::vm_files::State {
            agents: crate::vm_files::placed(&["ops"]),
            ..Default::default()
        };
        crate::vm_files::save(&w.there, &s).unwrap();
        w.there(|c| c.agents.get_mut("ops").unwrap().files = Place::Vm);
        let rename = |w: &World, from: &str, to: &str| {
            let mut c = Config::load(&w.here).unwrap();
            let s = Store::open(&w.here).unwrap();
            super::super::agent::rename_agent(&w.here, &mut c, &s, from, to, "user").unwrap();
        };
        rename(&w, "ops", "ops2");
        rename(&w, "ops2", "ops3");
        rename(&w, "lead", "boss");
        w.here(|c| {
            c.agents.insert("web".into(), agent("default"));
        });
        for _ in 0..2 {
            let v = w.sync();
            assert!(!v.done && v.waiting.len() == 1, "{v:?}");
            assert!(
                v.waiting[0].starts_with("ops: ") && v.waiting[0].contains("ops3"),
                "{v:?}"
            );
            let c = w.cfg();
            assert_eq!(c.agents.keys().collect::<Vec<_>>(), ["boss", "ops", "web"]);
            assert_eq!(c.agents["boss"].handoff_to, ["ops"]);
            assert_eq!(c.agents["ops"].files, Place::Vm);
        }
        s.agents.clear();
        crate::vm_files::save(&w.there, &s).unwrap();
        w.there(|c| c.agents.get_mut("ops").unwrap().files = Place::Mac);
        let v = w.sync();
        assert!(v.done, "{v:?}");
        let c = w.cfg();
        assert_eq!(c.agents.keys().collect::<Vec<_>>(), ["boss", "ops3", "web"]);
        assert_eq!(c.agents["boss"].handoff_to, ["ops3"]);
    }

    /// 自己也跟著別台時不往下送；不跟著的 key 送來的不收
    #[test]
    fn settings_come_only_from_the_computer_that_is_followed() {
        let mut w = World::new();
        w.there(|c| c.host_access.follows = Some(KEY.replace("AAA", "BBB")));
        let v = w.sync();
        assert!(v.problem.unwrap().contains("no longer follow"));
        assert!(w.cfg().agents.is_empty());
        w.here(|c| {
            c.host_access.enabled = true;
            c.host_access.follows = Some(KEY.into());
        });
        w.progress = Progress::default();
        assert!(w.try_sync().unwrap_err().contains("not passed on"));
    }

    #[test]
    fn altered_parts_and_names_are_refused() {
        let w = World::new();
        let ctx = w.ctx();
        let send = |v: Value| receive(&ctx, KEY, v);
        let part = |hash: &str, sha: &str, offset: u64, size: u64, data: &[u8]| {
            send(
                json!({"hash": hash, "part": {"sha256": sha, "offset": offset, "size": size,
                                               "data": sanitize::base64(data)}}),
            )
        };
        let h = sha256_hex(b"{}");
        for bad in [
            "../../../settings.toml",
            "",
            &h.to_uppercase(),
            &format!("{h}/"),
            &format!("{h}\n"),
        ] {
            assert!(send(json!({"hash": bad})).is_err(), "{bad}");
            assert!(part(&h, bad, 0, 2, b"{}").is_err(), "{bad}");
        }
        assert!(send(json!({"hash": h, "extra": 1})).is_err());
        // 沒有要過的內容、對不起來的大小與雜湊、接不上的位置
        assert!(part(&h, &sha256_hex(b"x"), 0, 1, b"x").is_err());
        assert!(part(&h, &h, 0, 1, b"{}").is_err());
        assert!(part(&h, &h, 0, 2, b"[]").is_err());
        assert!(part(&h, &h, 1, 2, b"}").is_err());
        assert!(part(&h, &h, u64::MAX, u64::MAX, b"{}").is_err());
        assert!(part(&h, &h, 0, MAX_MANIFEST + 1, b"{}").is_err());

        // 完整但不合格的一份：路徑穿越、不屬於它的 Agent、不合格的設定
        let good = serde_json::to_value(collect(&w.here, &Config::load(&w.here).unwrap()).unwrap()).unwrap();
        let blob = json!({"sha256": sha256_hex(b"hi"), "size": 2});
        let before = std::fs::read(w.there.path("settings.toml")).unwrap();
        for (at, value) in [
            ("/agents", json!({"../x": blob})),
            ("/memory", json!({"nope": blob})),
            ("/claude", json!({"../../settings.toml": blob})),
            ("/claude", json!({"/etc/passwd": blob})),
            ("/claude", json!({"skills/x/../../../y": blob})),
            ("/config/agent/image_max_age_days", json!(-1)),
            ("/config/network", json!(["*"])),
            ("/config/network", json!(["a.example\n.com"])),
            ("/config/network_paused", json!("x")),
            ("/config/host_access/follows", json!("x")),
            (
                "/renames",
                json!([{"seq": 1, "kind": "agent", "from": "../a", "to": "b"}]),
            ),
        ] {
            let mut m = good.clone();
            match m.pointer_mut(at) {
                Some(v) => *v = value,
                None => m.pointer_mut("/config").unwrap()[at.rsplit('/').next().unwrap()] = value,
            }
            let body = serde_json::to_vec(&m).unwrap();
            let hash = sha256_hex(&body);
            part(&hash, &hash, 0, body.len() as u64, &body).unwrap();
            let mut v = send(json!({"hash": hash})).unwrap();
            if v["need"].as_array().is_some_and(|n| !n.is_empty()) && v["need"][0] != json!(hash) {
                for n in v["need"].as_array().unwrap().clone() {
                    if n == json!(sha256_hex(b"hi")) {
                        part(&hash, n.as_str().unwrap(), 0, 2, b"hi").unwrap();
                    }
                }
                v = send(json!({"hash": hash})).unwrap();
            }
            assert_ne!(v["view"]["done"], json!(true), "{at}: {v}");
            assert_eq!(
                std::fs::read(w.there.path("settings.toml")).unwrap(),
                before,
                "{at}: {v}"
            );
        }
        assert!(!w.there.root.join("../y").exists() && !w.there.path("y").exists());
    }

    /// 這台的 WebUI 與 CLI 不能改跟著的設定；依機器而定的與 Secret 可以
    #[test]
    fn followed_settings_are_changed_only_on_the_other_computer() {
        use clap::Parser;
        let mut w = World::new();
        w.sync();
        w.there(|c| c.package.npm.push("extra".into()));
        let op = |name: &str, args: Value| {
            let line = json!({"id": 1, "op": name, "actor": "uran", "args": args}).to_string();
            let op = uran_web_proto::wire::Request::parse(line.as_bytes()).unwrap().op;
            guard(&w.there, &op)
        };
        let set = |key: &str, v: Value| op("config.set", json!({"changes": [{"key": key, "value": v}]}));
        assert!(
            set("agent.image_max_age_days", json!(3))
                .unwrap_err()
                .contains("follow mac")
        );
        assert!(set("agent.prevent_sleep", json!(false)).is_ok());
        let both = json!({"changes": [{"key": "agent.prevent_sleep", "value": false},
                                      {"key": "agent.image_max_age_days", "value": 3}]});
        assert!(op("config.set", both).is_err());
        let domain = json!({"domain": "example.com", "include_subdomains": false});
        assert!(op("network.allow", domain).is_err());
        assert!(op("agents.delete", json!({"name": "web"})).is_err());
        assert!(op("mcp.remove", json!({"environment": "default", "name": "x"})).is_err());
        assert!(op("network.list", json!({})).is_ok());
        assert!(op("ssh.remove", json!({"name": "x"})).is_ok());

        // 資料庫的永久轉送是各台自己的
        assert!(op("forward.db", json!({"port": 15432, "minutes": 1, "permanent": true})).is_ok());
        assert!(op("forward.stop", json!({"port": 15432, "permanent": true})).is_ok());
        let env = json!({"port": 15432, "permanent": true, "environment": "default"});
        assert!(op("forward.stop", env).is_err());
        // token 屬於另一個 GitLab 時，GitLab 的設定都是這台自己的
        let projects = || set("gitlab.projects", json!(["a/b"]));
        w.there(|c| c.gitlab.url = "https://gitlab.internal".into());
        assert!(projects().is_err(), "no token");
        secrets::set(&w.there, "gitlab-bot-token", "glpat-SECRETVALUE123").unwrap();
        assert!(projects().is_ok());
        assert!(set("github.repos", json!(["a/b"])).is_err());
        assert!(set("agent.image_max_age_days", json!(3)).is_err());
        w.there(|c| c.gitlab.url = Config::default().gitlab.url);
        assert!(projects().is_err());

        let cli = |args: &str| {
            let all = std::iter::once("uran").chain(args.split(' '));
            let c = crate::cli::Cli::try_parse_from(all).unwrap_or_else(|e| panic!("{args}: {e}"));
            guard_cli(&w.ctx(), &c.command)
        };
        for no in [
            "network allow example.com",
            "network remove github.com",
            "package allow npm x",
            "config set agent.image_max_age_days 3",
            "config unset agent.image_max_age_days",
            "agent web --remove",
            "agent web --rename x",
            "env add x",
            "env remove x",
            "env secret set default NEW",
            "env mcp add default x https://mcp.example.com/mcp",
            "env mcp remove default x",
            "config set lobby.enabled true",
            "db enable",
            "claude remove skills/x",
        ] {
            assert!(cli(no).is_err_and(|e| e.0.contains("follow mac")), "{no}");
        }
        for yes in [
            "network list",
            "config get",
            "config set agent.memory 3g",
            "package remove npm extra",
            "env list",
            "claude list",
            "env mcp list default",
            "config set web.dev_port 1790",
            "agent web",
            "host allow --stop",
            "secret list",
            "start",
        ] {
            assert!(cli(yes).is_ok(), "{yes}");
        }
        // 沒有跟著時都可以
        w.there(|c| c.host_access.follows = None);
        assert!(cli("env add x").is_ok());
    }

    /// 移除或換網址的 registry，憑證不留給之後同名的
    #[test]
    fn registry_credentials_never_move_to_another_address() {
        let mut w = World::new();
        let corp = |url: &str, auth| registry::Upstream {
            name: "corp".into(),
            url: Some(url.into()),
            auth,
            allow_http: false,
            ca: None,
            public_redirect: Default::default(),
        };
        let secret = registry::secret_name("corp");
        let put = |w: &mut World, list: Vec<registry::Upstream>| {
            w.here(|c| c.package.upstreams.npm = list.clone());
            w.sync();
            secrets::is_set(&w.there, &secret).unwrap()
        };
        let (a, b) = ("https://npm.corp.example/", "https://evil.example/");
        use registry::Auth::{Bearer, None as Open};
        for between in [None, Some(corp(b, Open)), Some(corp(a, Open))] {
            put(&mut w, vec![corp(a, Bearer)]);
            secrets::set(&w.there, &registry::secret_name("corp"), "tok-SECRETVALUE123").unwrap();
            assert!(put(&mut w, vec![corp(a, Bearer)]), "same address");
            put(&mut w, between.clone().into_iter().collect());
            assert!(!put(&mut w, vec![corp(b, Bearer)]), "{between:?}");
            put(&mut w, vec![corp(a, Bearer)]);
            secrets::set(&w.there, &registry::secret_name("corp"), "tok-SECRETVALUE123").unwrap();
            let mut plain = corp("http://npm.corp.example/", Bearer);
            plain.allow_http = true;
            assert!(!put(&mut w, vec![plain]), "plain text");
        }
    }

    /// 不再跟著之後，原本的設定還在；再次跟著也不蓋掉
    #[test]
    fn the_backup_survives_forgetting() {
        let mut w = World::new();
        w.there(|c| c.package.npm = vec!["first".into()]);
        w.sync();
        forget(&w.there).unwrap();
        let read = |w: &World, d: &str| {
            std::fs::read_to_string(w.there.path("state/follow").join(d).join("settings.toml")).unwrap()
        };
        assert!(read(&w, "before").contains("first"));
        assert!(known(&w.there).is_empty());
        w.there(|c| c.package.npm = vec!["second".into()]);
        w.sync();
        assert!(read(&w, "before").contains("second"));
        assert!(read(&w, "before-1").contains("first"));
    }

    /// `uran host direct` 允許的：那裡相同設定的 Agent 可以指揮這台的
    #[test]
    fn coordinating_agents_reach_back_only_to_what_is_allowed() {
        let mut w = World::new();
        w.here(|c| {
            c.agents.insert("ops".into(), agent("default"));
            let a = c.agents.get_mut("web").unwrap();
            a.modes = vec![agents::MODE_COORDINATE.into()];
            a.coordinates = vec!["ops".into()];
        });
        w.sync();
        assert_eq!(w.cfg().agents["web"].coordinates, ["ops"]);
        w.here(|c| c.hosts.get_mut("vm").unwrap().directs = vec!["ops".into()]);
        w.sync();
        assert_eq!(w.cfg().agents["web"].coordinates, ["ops", "mac:ops"]);
        w.here(|c| c.hosts.get_mut("vm").unwrap().directs.clear());
        w.sync();
        assert_eq!(w.cfg().agents["web"].coordinates, ["ops"]);
    }
}

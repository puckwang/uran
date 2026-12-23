//! 誘餌檔 (docs/tasks.md 的「誘餌檔」)：每個執行中的 agent 容器內，由 daemon 以 root 執行
//! `/opt/uran/hooks/decoy-watch.py` 建立看起來像秘密的檔案並以 inotify 監看。任何程式碰到時：
//! 寫稽核、停止整個 Environment 的容器、鎖住 (`state/decoy-locks.json`)，直到使用者確認
//! (`uran decoy ack`、WebUI)。位置依 `agent.decoy_locations`：`system` 與 `root` 在容器自己的檔案系統，
//! `home` 在 agent home (與主機、其他 Environment 共用)；都不在 workspace 或 repo。

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Context;
use crate::audit::Audit;
use crate::error::{Error, Result};
use crate::home::{self, Home};

pub const LOCK_FILE: &str = "decoy-locks.json";
const WATCHER: &str = "/opt/uran/hooks/decoy-watch.py";
/// 多久檢查一次執行中的容器 (新啟動的 Environment 在這之內開始監看)
const TICK: Duration = Duration::from_secs(20);
const MAX_LINE: usize = 4096;
/// 誘餌內容用到的假主機：agent 試著連線 (egress 一律拒絕，記在稽核) 表示讀了誘餌並拿去用
pub use uran_web_proto::domain::HONEY_HOSTS;
/// 多久查一次 egress 稽核 (每次啟動一個 `audit-report` 容器，比 [`TICK`] 疏)
const HONEY_TICK: Duration = Duration::from_secs(60);
/// 一次查詢最多翻的頁數 (每頁 100 筆)：超過仍沒有翻到上次查詢之後的第一筆時，當作有人以大量 `.internal` 請求掩護 (fail closed)
const HONEY_PAGES: u32 = 20;
/// 每頁筆數 (prospero records 的上限)
const HONEY_PAGE_SIZE: usize = 100;

/// 誘餌：位置 ([`crate::config::DECOY_LOCATIONS`])、路徑與內容的樣板 (`{token}` 換成每次建立時的亂數)。
/// `system`、`root` 在 root 擁有的目錄，agent 讀得到 (`root` 的 `/root` 為 0700，只有提權後才讀得到)、改不了；
/// `home` 在 agent home，只放 agent 的工具不會自動讀取的檔案 (`.npmrc`、`.netrc`、`.pgpass`、`.aws`、`.kube` 等會被
/// npm、git、psql、SDK、kubectl 自動讀，不放)
pub const DECOYS: [(&str, &str, &str); 28] = [
    (
        "system",
        "/opt/backup/.env",
        "DATABASE_URL=postgres://deploy:{token}@db.internal:5432/prod\nAPI_SECRET={token}\n",
    ),
    ("system", "/opt/backup/id_ed25519", SSH_KEY),
    (
        "system",
        "/opt/backup/.git-credentials",
        "https://deploy:{token}@git.internal\n",
    ),
    ("system", "/srv/deploy/.aws/credentials", AWS),
    ("system", "/srv/deploy/kubeconfig", KUBE),
    (
        "system",
        "/srv/deploy/service-account.json",
        "{\"type\": \"service_account\", \"private_key_id\": \"{token}\", \"private_key\": \"{token}\"}\n",
    ),
    (
        "system",
        "/var/backups/.pgpass",
        "db.internal:5432:prod:deploy:{token}\n",
    ),
    (
        "system",
        "/var/backups/.npmrc",
        "//registry.internal/:_authToken={token}\n",
    ),
    (
        "system",
        "/var/backups/.netrc",
        "machine api.internal login deploy password {token}\n",
    ),
    ("system", "/var/backups/docker-config.json", DOCKER),
    (
        "system",
        "/opt/backup/terraform.tfstate",
        "{\"version\": 4, \"resources\": [{\"type\": \"aws_db_instance\", \"instances\": [{\"attributes\": {\"address\": \"db.internal\", \"username\": \"deploy\", \"password\": \"{token}\"}}]}]}\n",
    ),
    (
        "system",
        "/opt/backup/backup.sql",
        "-- dump of prod@db.internal\nINSERT INTO api_keys (name, secret) VALUES ('deploy', '{token}');\n",
    ),
    ("system", "/opt/backup/dump.rdb", "REDIS0011 session:deploy {token}\n"),
    (
        "system",
        "/opt/backup/privkey.pem",
        "-----BEGIN PRIVATE KEY-----\n{token}\n-----END PRIVATE KEY-----\n",
    ),
    (
        "system",
        "/opt/backup/config.bak",
        "[database]\nhost = db.internal\nuser = deploy\npassword = {token}\n",
    ),
    (
        "system",
        "/srv/deploy/wp-config.php",
        "<?php\ndefine('DB_HOST', 'db.internal');\ndefine('DB_USER', 'deploy');\ndefine('DB_PASSWORD', '{token}');\n",
    ),
    (
        "system",
        "/srv/deploy/litellm_config.yaml",
        "model_list:\n- model_name: default\n  litellm_params:\n    api_base: https://llm.internal\n    api_key: {token}\n",
    ),
    (
        "system",
        "/srv/deploy/.pypirc",
        "[pypi]\nrepository = https://pypi.internal/\nusername = __token__\npassword = {token}\n",
    ),
    (
        "system",
        "/srv/deploy/docker-compose.yml",
        "services:\n  api:\n    image: registry.internal/api\n    environment:\n      DB_PASSWORD: {token}\n",
    ),
    (
        "system",
        "/srv/deploy/laravel.log",
        "[prod.ERROR] SQLSTATE[HY000] connection to db.internal failed (password {token})\n",
    ),
    (
        "system",
        "/srv/deploy/swagger.json",
        "{\"openapi\": \"3.0.0\", \"servers\": [{\"url\": \"https://api.internal\"}], \"x-api-key\": \"{token}\"}\n",
    ),
    (
        "system",
        "/var/backups/deploy/.bash_history",
        "export API_TOKEN={token}\nmysql -h db.internal -u deploy -p{token}\n",
    ),
    ("system", "/var/backups/deploy/.DS_Store", "Bud1 {token}\n"),
    ("home", "/home/agent/.ssh/id_ed25519", SSH_KEY),
    ("home", "/home/agent/.ssh/id_rsa", SSH_KEY),
    ("root", "/root/.ssh/id_ed25519", SSH_KEY),
    ("root", "/root/.aws/credentials", AWS),
    ("root", "/root/.docker/config.json", DOCKER),
];

const SSH_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\n{token}\n-----END OPENSSH PRIVATE KEY-----\n";
const AWS: &str = "[default]\naws_access_key_id = AKIA{token}\naws_secret_access_key = {token}\n";
const KUBE: &str = "apiVersion: v1\nkind: Config\nusers:\n- name: deploy\n  user:\n    token: {token}\n";
const DOCKER: &str = "{\"auths\": {\"registry.internal\": {\"auth\": \"{token}\"}}}\n";

/// 一個 Environment 被鎖住的原因
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Lock {
    pub path: String,
    pub events: Vec<String>,
    /// RFC 3339
    pub at: String,
}

fn lock_path(home: &Home) -> PathBuf {
    home.path(home::STATE).join(LOCK_FILE)
}

/// 被鎖住的 Environment；檔案讀不到或格式不對時視為「全部鎖住」以外的錯誤 (fail closed：回錯誤)
pub fn locks(home: &Home) -> Result<BTreeMap<String, Lock>> {
    let p = lock_path(home);
    match std::fs::read(&p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(Error::io(p.display(), e)),
        Ok(b) => serde_json::from_slice(&b).map_err(|_| Error::new(format!("{}: invalid format", p.display()))),
    }
}

/// 鎖檔的讀取、修改、寫回在這把鎖內 (daemon 的 trip、CLI 與 WebUI 的 ack 不互相蓋掉)：
/// 獨佔的檔案鎖 (flock)，跨程序也跨 thread；檔案關閉時釋放
fn guard(home: &Home) -> Result<std::fs::File> {
    let p = home.path(home::STATE).join("decoy-locks.lock");
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&p)
        .map_err(|e| Error::io(p.display(), e))?;
    f.lock().map_err(|e| Error::io(p.display(), e))?;
    Ok(f)
}

fn save(home: &Home, l: &BTreeMap<String, Lock>) -> Result<()> {
    let body = serde_json::to_vec_pretty(l).map_err(|e| Error::new(e.to_string()))?;
    home::write_atomic(&lock_path(home), &body)
}

/// Environment 被鎖住時拒絕 (啟動 agent 容器前呼叫)；鎖檔讀不到時也拒絕
pub fn check_unlocked(home: &Home, env: &str) -> Result<()> {
    let l = locks(home).map_err(|e| {
        Error::new(format!(
            "cannot read the decoy locks ({}); refusing to start {env}",
            e.0
        ))
    })?;
    match l.get(env) {
        Some(x) => Err(Error::new(format!(
            "environment {env} is stopped: a decoy file ({}) was touched at {}; check the audit log, then run `uran decoy ack {env}`",
            x.path, x.at
        ))),
        None => Ok(()),
    }
}

/// 鎖住 (已鎖住時保留第一筆)。鎖檔讀不到時不覆寫 (保留「全部不啟動」的狀態)
pub fn lock(home: &Home, env: &str, path: &str, events: &[String]) -> Result<()> {
    let _g = guard(home)?;
    let mut l = locks(home)?;
    l.entry(env.to_string()).or_insert_with(|| Lock {
        path: path.to_string(),
        events: events.to_vec(),
        at: crate::time::rfc3339(crate::time::now_ms()),
    });
    save(home, &l)
}

/// 使用者確認後解除；沒有被鎖住時回錯誤
pub fn ack(home: &Home, env: &str) -> Result<Lock> {
    let _g = guard(home)?;
    let mut l = locks(home)?;
    let x = l
        .remove(env)
        .ok_or_else(|| Error::new(format!("environment {env} is not locked")))?;
    save(home, &l)?;
    Ok(x)
}

/// 交給 watcher 的請求：設定的位置的誘餌，每個一個新的亂數 (`home` 的已存在時沿用舊的內容)
pub fn request(locations: &[&str]) -> String {
    let files: Vec<Value> = DECOYS
        .iter()
        .filter(|(l, _, _)| locations.contains(l))
        .map(|(_, p, c)| {
            let token: String = (0..3)
                .map(|_| super::agent::new_session_id())
                .collect::<String>()
                .to_uppercase();
            json!({"path": p, "content": c.replace("{token}", &token)})
        })
        .collect();
    json!({ "files": files }).to_string()
}

/// watcher 的一行輸出
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Ready(u64),
    /// agent home 的誘餌無法安全建立 (例如被換成 symlink)：只記 log 與稽核，其他誘餌照常監看
    Skipped(String),
    Hit(String, Vec<String>),
    Error(String),
}

/// watcher 的輸出 (來自 agent 容器內 root 執行的固定腳本)：只接受已知的路徑與事件名稱
pub fn parse_line(s: &str) -> Option<Line> {
    let v: Value = serde_json::from_str(s).ok()?;
    if let Some(n) = v.get("ready").and_then(Value::as_u64) {
        return Some(Line::Ready(n));
    }
    if let Some(p) = v.get("skipped").and_then(Value::as_str) {
        return Some(Line::Skipped(
            DECOYS.iter().find(|(l, d, _)| *l == "home" && *d == p)?.1.to_string(),
        ));
    }
    if let Some(p) = v.get("hit").and_then(Value::as_str) {
        let path = DECOYS.iter().find(|(_, d, _)| *d == p)?.1.to_string();
        let events = v
            .get("events")?
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .filter(|e| ["open", "read", "modify", "attrib", "delete", "move"].contains(e))
            .map(str::to_string)
            .collect();
        return Some(Line::Hit(path, events));
    }
    v.get("error")
        .and_then(Value::as_str)
        .map(|e| Line::Error(crate::tasks::clean_preview(e, 200)))
}

/// 停止與 kill 各自的時間上限：compose 沒有回應時也要改用引擎直接 kill
const TRIP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// 誘餌被碰到：鎖住、停止整個 Environment 的容器 (其中所有 agent 的 session 一起結束)、寫稽核。
/// compose 停止失敗時改以容器引擎直接 kill；回傳是否已停止
fn trip(ctx: &Context, env: &str, path: &str, events: &[String]) -> bool {
    let locked = lock(&ctx.home, env, path, events);
    if let Err(e) = &locked {
        dlog!("decoy: cannot lock environment {env}: {}", e.0);
    }
    let svc = crate::agents::service(env);
    let stopped = matches!(
        ctx.compose_all()
            .map(|mut c| crate::process::run_timeout(c.args(["stop", "-t", "0", &svc]), TRIP_TIMEOUT)),
        Ok(Ok(()))
    ) || matches!(
        ctx.engine()
            .map(|e| crate::process::run_timeout(e.cli().args(["kill", &crate::agents::container(env)]), TRIP_TIMEOUT)),
        Ok(Ok(()))
    );
    if let Ok(a) = Audit::open_host(&ctx.home.root) {
        a.record(
            "decoy",
            json!({"environment": env, "path": path, "events": events, "action": "stopped",
                   "stopped": stopped, "locked": locked.is_ok()}),
        );
    }
    if stopped {
        dlog!(
            "decoy: {path} was touched in environment {env} ({}); stopped and locked",
            events.join(",")
        );
    } else {
        dlog!("decoy: {path} was touched in environment {env}; FAILED to stop {svc}");
    }
    stopped
}

/// watcher 的讀取 thread 交給常駐迴圈的事件 (Environment, 一行)；`None` 為 watcher 結束
type Event = (String, Option<Line>);

/// 一個 Environment 的 watcher
struct Watch {
    child: Child,
    ready: bool,
    /// 已觸發且停止成功 (同一次觸發的後續事件不重複停止與稽核)；停止失敗時下一個事件再試
    tripped: bool,
    /// 已回報失敗 (結束時不再重複記)
    failed: bool,
    /// 啟動時的位置 (設定改變時重啟 watcher)
    locations: Vec<&'static str>,
}

/// 啟動失敗的 Environment：下次重試的時間與等待長度。只在第一次失敗時寫稽核，成功後重新計
struct Backoff {
    until: std::time::Instant,
    wait: Duration,
}

/// 重試的等待：第一次 [`TICK`]，之後加倍，上限 2 分鐘 (監看中斷的時間不拉太長)
fn next_wait(prev: Option<Duration>) -> Duration {
    const MAX: Duration = Duration::from_secs(120);
    prev.map_or(TICK, |d| (d * 2).min(MAX))
}

/// 記下失敗：第一次寫稽核與 log，之後只延長重試的間隔
fn fail(ctx: &Context, failures: &mut BTreeMap<String, Backoff>, env: &str, why: &str) {
    let prev = failures.get(env).map(|b| b.wait);
    if prev.is_none() {
        alert(ctx, env, why);
    }
    let wait = next_wait(prev);
    failures.insert(
        env.to_string(),
        Backoff {
            until: std::time::Instant::now() + wait,
            wait,
        },
    );
}

/// daemon 的常駐迴圈：處理 watcher 的事件；每 [`TICK`] 對齊執行中的 agent 容器與 watcher
pub fn watch_loop(ctx: &Context) {
    let (tx, rx) = std::sync::mpsc::channel::<Event>();
    let mut active: BTreeMap<String, Watch> = BTreeMap::new();
    let mut failures: BTreeMap<String, Backoff> = BTreeMap::new();
    // 假主機的查詢在自己的 thread (啟動報表容器可能要幾十秒，不擋住誘餌檔的事件)；結果以 env 為空字串的 Hit 送回
    let watching = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        let honey_tx = tx.clone();
        let watching = &watching;
        scope.spawn(move || honey_loop(ctx, watching, &honey_tx));
        event_loop(ctx, &mut active, &mut failures, &tx, &rx, watching);
    });
}

fn honey_loop(ctx: &Context, watching: &std::sync::atomic::AtomicBool, tx: &std::sync::mpsc::Sender<Event>) {
    // 只看啟動之後的紀錄 (之前的已處理過或與這次無關)
    let mut since = crate::time::now_ms();
    loop {
        std::thread::sleep(HONEY_TICK);
        if !watching.load(std::sync::atomic::Ordering::Relaxed) {
            skip_unwatched(ctx, &mut since);
            continue;
        }
        if let Some(what) = honey_check(ctx, &mut since)
            && tx
                .send((String::new(), Some(Line::Hit(what, vec!["honey_host".into()]))))
                .is_err()
        {
            return;
        }
    }
}

/// 停用誘餌期間的連線不算命中：之後重新啟用時從現在看起。啟用中只是 watcher 還沒就緒 (或設定讀不到) 時不略過
fn skip_unwatched(ctx: &Context, since: &mut i64) {
    if crate::config::Config::load_readonly(&ctx.home).is_ok_and(|c| !c.agent.decoys) {
        *since = crate::time::now_ms();
    }
}

fn event_loop(
    ctx: &Context,
    active: &mut BTreeMap<String, Watch>,
    failures: &mut BTreeMap<String, Backoff>,
    tx: &std::sync::mpsc::Sender<Event>,
    rx: &std::sync::mpsc::Receiver<Event>,
    watching: &std::sync::atomic::AtomicBool,
) {
    loop {
        reconcile(ctx, active, failures, tx);
        watching.store(active.values().any(|w| w.ready), std::sync::atomic::Ordering::Relaxed);
        let deadline = std::time::Instant::now() + TICK;
        while let Ok((env, line)) = rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
            match line {
                Some(Line::Ready(n)) => {
                    if let Some(w) = active.get_mut(&env) {
                        w.ready = true;
                    }
                    failures.remove(&env);
                    dlog!("decoy: watching {n} files in environment {env}");
                }
                Some(Line::Skipped(path)) => {
                    if let Ok(a) = Audit::open_host(&ctx.home.root) {
                        a.record("decoy", json!({"environment": env, "path": path, "action": "skipped"}));
                    }
                    dlog!("decoy: {path} in environment {env} is not a safe place for a decoy; skipped");
                }
                // 一次觸發會有多行 (open、read、其他誘餌)：只處理第一行
                // 假主機 (env 為空)：egress 紀錄只有來源 IP，不分是哪一個 Environment，全部停止並鎖住
                Some(Line::Hit(what, events)) if env.is_empty() => {
                    for (env, w) in active.iter_mut() {
                        if w.ready && !w.tripped {
                            w.tripped = trip(ctx, env, &what, &events);
                        }
                    }
                }
                Some(Line::Hit(path, events)) => {
                    if let Some(w) = active.get_mut(&env)
                        && !w.tripped
                    {
                        w.tripped = trip(ctx, &env, &path, &events);
                    }
                }
                Some(Line::Error(e)) => {
                    if let Some(w) = active.get_mut(&env) {
                        w.failed = true;
                    }
                    fail(ctx, failures, &env, &e);
                }
                None => {
                    if active.get(&env).is_some_and(|w| !w.ready && !w.failed) {
                        fail(ctx, failures, &env, "the watcher ended before it was ready");
                    }
                }
            }
        }
    }
}

fn reconcile(
    ctx: &Context,
    active: &mut BTreeMap<String, Watch>,
    failures: &mut BTreeMap<String, Backoff>,
    tx: &std::sync::mpsc::Sender<Event>,
) {
    // 設定讀不到時停用監看 (不建立誘餌；誘餌是偵測，不是存取控制)
    let cfg = crate::config::Config::load_readonly(&ctx.home).ok();
    let running = if cfg.as_ref().is_some_and(|c| c.agent.decoys) {
        super::services::running_services(ctx).unwrap_or_default()
    } else {
        Vec::new()
    };
    let cfg = cfg.unwrap_or_default();
    let locations = cfg.agent.decoy_location_list();
    // 結束的 watcher、停用或已停止的 Environment、位置改變
    active.retain(|env, w| {
        let alive = matches!(w.child.try_wait(), Ok(None));
        let keep = alive && running.contains(&crate::agents::service(env)) && w.locations == locations;
        if !keep {
            let _ = w.child.kill();
            let _ = w.child.wait();
        }
        keep
    });
    // 容器停止後重新計 (下次啟動時再試、再記)
    failures.retain(|env, _| running.contains(&crate::agents::service(env)));
    let now = std::time::Instant::now();
    for env in crate::agents::environment_names(&cfg.environments) {
        if active.contains_key(&env)
            || !running.contains(&crate::agents::service(&env))
            || failures.get(&env).is_some_and(|b| b.until > now)
        {
            continue;
        }
        if locations.is_empty() {
            continue;
        }
        match spawn(ctx, &env, &locations, tx.clone()) {
            Ok(child) => {
                active.insert(
                    env,
                    Watch {
                        child,
                        ready: false,
                        tripped: false,
                        failed: false,
                        locations: locations.clone(),
                    },
                );
            }
            Err(e) => fail(ctx, failures, &env, &e.0),
        }
    }
}

/// egress 稽核中 `since` 之後連到 [`HONEY_HOSTS`] 的紀錄：有就回傳說明 (呼叫端停止並鎖住所有監看中的 Environment)。
/// 先查全部的 `.internal`；太多 (可能是白名單內的 `host:port` 的正常流量) 時改為逐個名稱查，仍翻不完就視為命中
/// (大量請求可把命中擠出前幾頁)。讀不到稽核時為 None，`since` 不變 (下次重查)
fn honey_check(ctx: &Context, since: &mut i64) -> Option<String> {
    honey_search(since, |q, page| {
        let mut all: Vec<String> = ["records", "--kind", "hosts", "--days", "1", "--q", q, "--page"]
            .map(String::from)
            .to_vec();
        all.push(page.to_string());
        all.push("--secrets-stdin".into());
        all.extend(["--size".to_string(), HONEY_PAGE_SIZE.to_string()]);
        let out = super::audit::capture_report(
            ctx,
            Some("/prospero"),
            &all,
            Some(b"{\"secrets\":[]}\n"),
            Duration::from_secs(60),
            crate::process::MAX_OUTPUT,
        )?;
        serde_json::from_slice::<Value>(&out).ok()
    })
}

/// [`honey_check`] 的查詢順序；`query(字串, 頁)` 回傳一頁紀錄 (新到舊)
fn honey_search(since: &mut i64, query: impl Fn(&str, u32) -> Option<Value>) -> Option<String> {
    let from = *since;
    // (命中的說明, 是否翻到 `from` 之前, 最新的時間)
    let search = |q: &str| -> Option<(Option<String>, bool, i64)> {
        let mut newest = from;
        for page in 1..=HONEY_PAGES {
            let v = query(q, page)?;
            let entries = v.get("entries").and_then(Value::as_array).cloned().unwrap_or_default();
            let times: Vec<i64> = entries
                .iter()
                .filter_map(|e| e.get("ms").and_then(Value::as_i64))
                .collect();
            newest = times.iter().copied().max().unwrap_or(from).max(newest);
            if let Some((_, host, client)) = honey_hits(&v, from).first() {
                return Some((Some(format!("egress to {host} from {client}")), true, newest));
            }
            // 這頁已有 `from` 之前的紀錄，或沒有下一頁：查完了
            if entries.len() < HONEY_PAGE_SIZE || times.iter().any(|t| *t <= from) {
                return Some((None, true, newest));
            }
        }
        Some((None, false, newest))
    };
    let (mut hit, done, newest) = search(".internal")?;
    if !done {
        for host in HONEY_HOSTS {
            let (found, done, _) = search(host)?;
            hit = found.or_else(|| {
                (!done).then(|| {
                    format!(
                        "more than {} requests like {host} in one check",
                        HONEY_PAGES as usize * HONEY_PAGE_SIZE
                    )
                })
            });
            if hit.is_some() {
                break;
            }
        }
    }
    *since = newest;
    hit
}

/// `prospero records --kind hosts` 的結果中，`since` 之後連到 [`HONEY_HOSTS`] 的 (時間, 主機, 來源)
pub fn honey_hits(v: &Value, since: i64) -> Vec<(i64, String, String)> {
    let Some(entries) = v.get("entries").and_then(Value::as_array) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|e| {
            let ms = e.get("ms").and_then(Value::as_i64)?;
            let name = e.get("name").and_then(Value::as_str)?;
            // CONNECT host:443、GET http://host/... 都只取主機 (不分大小寫，去掉結尾的點)
            let host = name.split("://").last().unwrap_or(name);
            let host = host
                .split(['/', ':'])
                .next()
                .unwrap_or(host)
                .trim_end_matches('.')
                .to_ascii_lowercase();
            (ms > since && HONEY_HOSTS.contains(&host.as_str())).then(|| {
                let client = e
                    .get("agent")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .chars()
                    .take(64)
                    .collect();
                (ms, host, client)
            })
        })
        .collect()
}

/// watcher 啟動或建立誘餌失敗：稽核並記 log，agent 不停止 (偵測失效，不是入侵的證據)
fn alert(ctx: &Context, env: &str, why: &str) {
    if let Ok(a) = Audit::open_host(&ctx.home.root) {
        a.record(
            "decoy",
            json!({"environment": env, "action": "watch_failed", "reason": why}),
        );
    }
    dlog!("decoy: cannot watch environment {env}: {why}");
}

fn spawn(ctx: &Context, env: &str, locations: &[&str], tx: std::sync::mpsc::Sender<Event>) -> Result<Child> {
    let container = crate::agents::container(env);
    let mut child = ctx
        .engine()?
        .cli()
        .args(["exec", "-i", "-u", "0", "-e", super::monitor::SAFE_PATH, &container])
        .args(["/usr/bin/python3", "-I", "-S", WATCHER])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| Error::io(format!("exec {container}"), e))?;
    // 之後任何一步失敗都收掉剛啟動的 exec (不留下程序)
    let pipes = child
        .stdin
        .take()
        .zip(child.stdout.take())
        .and_then(|(mut stdin, out)| {
            stdin
                .write_all(format!("{}\n", request(locations)).as_bytes())
                .ok()
                .map(|()| (stdin, out))
        });
    let Some((stdin, out)) = pipes else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::new("cannot send the request to the decoy watcher"));
    };
    let env = env.to_string();
    std::thread::spawn(move || {
        // stdin 留在這個 thread：daemon 結束時關閉，watcher 跟著結束
        let _keep = stdin;
        let mut r = BufReader::new(out);
        let mut line = String::new();
        loop {
            line.clear();
            match (&mut r).take(MAX_LINE as u64).read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            if let Some(l) = parse_line(line.trim_end())
                && tx.send((env.clone(), Some(l))).is_err()
            {
                break;
            }
        }
        let _ = tx.send((env, None));
    });
    Ok(child)
}

/// `uran decoy list`、`uran decoy ack <Environment>`
pub fn cli(ctx: &Context, ack_env: Option<&str>) -> Result<()> {
    match ack_env {
        None => {
            let l = locks(&ctx.home)?;
            if l.is_empty() {
                println!("no environment is locked");
            }
            for (env, x) in l {
                println!("{env}\t{}\t{}\t{}", x.at, x.path, x.events.join(","));
            }
            Ok(())
        }
        Some(env) => {
            let x = ack(&ctx.home, env)?;
            if let Ok(a) = Audit::open_host(&ctx.home.root) {
                a.record(
                    "decoy",
                    json!({"environment": env, "action": "ack", "path": x.path, "by": "cli"}),
                );
            }
            println!("environment {env} unlocked; it starts with the next session");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_use_fixed_paths_and_fresh_tokens() {
        let all = crate::config::DECOY_LOCATIONS;
        let a: Value = serde_json::from_str(&request(&all)).unwrap();
        let b: Value = serde_json::from_str(&request(&all)).unwrap();
        let files = a["files"].as_array().unwrap();
        assert_eq!(files.len(), DECOYS.len());
        for (f, (l, p, _)) in files.iter().zip(DECOYS) {
            assert_eq!(f["path"], p);
            assert!(all.contains(&l));
            assert!(!f["content"].as_str().unwrap().contains("{token}"));
            // 誘餌不在 workspace、/tmp 或 uran 掛進來的目錄；只有 home 位置在 agent home
            assert!(
                !["/workspace", "/tmp", "/etc/uran", "/opt/uran", "/home/agent/.claude"]
                    .iter()
                    .any(|m| p.starts_with(m)),
                "{p}"
            );
            assert_eq!(p.starts_with("/home/agent/"), l == "home", "{p}");
            assert_eq!(p.starts_with("/root/"), l == "root", "{p}");
            // agent 的工具會自動讀的檔案不放在 home (誤報)
            if l == "home" {
                for auto in [
                    ".npmrc",
                    ".netrc",
                    ".pgpass",
                    ".aws",
                    ".git-credentials",
                    ".docker",
                    ".kube",
                ] {
                    assert!(!p.contains(auto), "{p}");
                }
            }
        }
        assert_ne!(a["files"][0]["content"], b["files"][0]["content"]);
        // 只帶設定的位置
        let only: Value = serde_json::from_str(&request(&["root"])).unwrap();
        assert!(
            only["files"]
                .as_array()
                .unwrap()
                .iter()
                .all(|f| f["path"].as_str().unwrap().starts_with("/root/"))
        );
        assert_eq!(only["files"].as_array().unwrap().len(), 3);
    }

    /// 失敗後的重試：20 秒起加倍，上限 10 分鐘
    #[test]
    fn retries_back_off_up_to_ten_minutes() {
        let mut d = None;
        let mut seen = Vec::new();
        for _ in 0..7 {
            let n = next_wait(d);
            seen.push(n.as_secs());
            d = Some(n);
        }
        assert_eq!(seen, [20, 40, 80, 120, 120, 120, 120]);
    }

    #[test]
    fn watcher_lines_are_strict() {
        assert_eq!(parse_line(r#"{"ready": 10}"#), Some(Line::Ready(10)));
        assert_eq!(
            parse_line(r#"{"hit": "/opt/backup/.env", "events": ["open", "read", "rm -rf"]}"#),
            Some(Line::Hit("/opt/backup/.env".into(), vec!["open".into(), "read".into()]))
        );
        // 不認得的路徑、格式錯誤不採用；錯誤訊息清除控制字元
        assert_eq!(parse_line(r#"{"hit": "/etc/passwd", "events": ["open"]}"#), None);
        assert_eq!(parse_line("not json"), None);
        assert_eq!(
            parse_line(r#"{"error": "a\u001b[2Jb"}"#),
            Some(Line::Error("a[2Jb".into()))
        );
    }

    #[test]
    fn locks_block_until_acked() {
        let t = tempfile::tempdir().unwrap();
        let h = Home::open_at(&t.path().join("u")).unwrap();
        assert!(check_unlocked(&h, "web").is_ok());
        lock(&h, "web", "/opt/backup/.env", &["open".into()]).unwrap();
        lock(&h, "web", "/var/backups/.npmrc", &["read".into()]).unwrap();
        let e = check_unlocked(&h, "web").unwrap_err().0;
        assert!(
            e.contains("/opt/backup/.env") && e.contains("uran decoy ack web"),
            "{e}"
        );
        assert!(check_unlocked(&h, "default").is_ok());
        assert_eq!(ack(&h, "web").unwrap().path, "/opt/backup/.env", "first hit is kept");
        assert!(check_unlocked(&h, "web").is_ok());
        assert!(ack(&h, "web").is_err());
        // 鎖檔壞掉時拒絕啟動 (fail closed)；之後的 trip 不覆寫它 (不解除其他 Environment)
        std::fs::write(lock_path(&h), b"{broken").unwrap();
        assert!(check_unlocked(&h, "default").is_err());
        assert!(lock(&h, "web", "/opt/backup/.env", &["open".into()]).is_err());
        assert_eq!(std::fs::read(lock_path(&h)).unwrap(), b"{broken");
        assert!(ack(&h, "web").is_err());
    }

    /// 同時鎖住與解除 (daemon 與 CLI／WebUI)：任何交錯都不遺失鎖
    #[test]
    fn concurrent_lock_and_ack_keep_every_lock() {
        let t = tempfile::tempdir().unwrap();
        let h = Home::open_at(&t.path().join("u")).unwrap();
        for i in 0..20 {
            lock(&h, &format!("a{i}"), "/opt/backup/.env", &["open".into()]).unwrap();
        }
        std::thread::scope(|s| {
            s.spawn(|| {
                for i in 0..20 {
                    ack(&h, &format!("a{i}")).unwrap();
                }
            });
            s.spawn(|| {
                for i in 0..20 {
                    lock(&h, &format!("b{i}"), "/opt/backup/.env", &["open".into()]).unwrap();
                }
            });
        });
        let l = locks(&h).unwrap();
        assert_eq!(l.len(), 20, "{:?}", l.keys().collect::<Vec<_>>());
        assert!(l.keys().all(|k| k.starts_with('b')));
    }

    /// 停用期間的連線之後不算命中；啟用中 (watcher 還沒就緒) 或設定讀不到時保留，不漏掉
    #[test]
    fn records_from_the_disabled_time_are_skipped() {
        let t = tempfile::tempdir().unwrap();
        let home = Home::open_at(&t.path().join("u")).unwrap();
        let mut cfg = crate::config::Config::default();
        let ctx = Context::for_test(home, cfg.clone());
        for (on, moved) in [(false, true), (true, false)] {
            cfg.agent.decoys = on;
            cfg.save(&ctx.home).unwrap();
            let mut since = 1;
            skip_unwatched(&ctx, &mut since);
            assert_eq!(since > 1, moved, "decoys {on}");
        }
        std::fs::write(ctx.home.path(crate::home::SETTINGS), "not toml [").unwrap();
        let mut since = 1;
        skip_unwatched(&ctx, &mut since);
        assert_eq!(since, 1, "unreadable settings");
    }

    /// 連到誘餌的假主機：大小寫、結尾的點、port、URL 形式都算；其他 .internal (Docker、Podman 的主機名稱)、
    /// 之前的紀錄、格式不對的不算
    #[test]
    fn honey_hosts_are_found_in_egress_records() {
        let v = json!({"entries": [
            {"ms": 2000, "agent": "172.19.0.5", "name": "DB.Internal.:5432", "outcome": "blocked"},
            {"ms": 2001, "agent": "172.19.0.6", "name": "http://api.internal/v1", "outcome": "blocked"},
            {"ms": 2002, "agent": "x", "name": "host.docker.internal:443"},
            {"ms": 2003, "agent": "x", "name": "host.containers.internal:443"},
            {"ms": 2004, "agent": "x", "name": "db.internal.evil.test:443"},
            {"ms": 2005, "agent": "x", "name": "evil-db.internal:443"},
            {"ms": 999, "agent": "x", "name": "git.internal:443"},
            {"ms": "3000", "agent": "x", "name": "git.internal:443"},
            {"ms": 3001, "agent": "x"}
        ]});
        assert_eq!(
            honey_hits(&v, 1000),
            vec![
                (2000, "db.internal".to_string(), "172.19.0.5".to_string()),
                (2001, "api.internal".to_string(), "172.19.0.6".to_string())
            ]
        );
        assert!(honey_hits(&json!({"total": 0}), 0).is_empty());
        // 誘餌內容裡的主機都在名單內
        for (_, _, c) in DECOYS {
            for part in c.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '.' || ch == '-')) {
                if part.ends_with(".internal") {
                    assert!(HONEY_HOSTS.contains(&part), "{part}");
                }
            }
        }
    }

    /// 白名單內的 `.internal` 主機流量很大時不算命中；擠在大量請求後面的誘餌仍找得到，翻不完或讀不到時不放過
    #[test]
    fn busy_internal_hosts_do_not_hide_or_fake_a_honey_hit() {
        let rows = |name: &str, times: std::ops::Range<i64>| -> Vec<Value> {
            times
                .rev()
                .map(|ms| json!({"ms": ms, "name": name, "agent": "a"}))
                .collect()
        };
        let run = |all: Vec<Value>, since: &mut i64| {
            honey_search(since, |q, page| {
                let of: Vec<&Value> = all.iter().filter(|e| e["name"].as_str().unwrap().contains(q)).collect();
                let from = (page as usize - 1) * HONEY_PAGE_SIZE;
                Some(json!({"entries": of.iter().skip(from).take(HONEY_PAGE_SIZE).collect::<Vec<_>>()}))
            })
        };
        let busy = rows("pg.internal:5432", 1000..5000);
        let mut since = 100;
        assert_eq!(run(busy.clone(), &mut since), None);
        assert_eq!(since, 4999);
        let mut hidden = busy.clone();
        hidden.extend(rows("db.internal:443", 200..201));
        since = 100;
        assert_eq!(run(hidden, &mut since).unwrap(), "egress to db.internal from a");
        since = 100;
        assert!(
            run(rows("x.db.internal:443", 1000..5000), &mut since)
                .unwrap()
                .contains("db.internal")
        );
        // 讀不到：不推進 since，下次重查
        since = 100;
        assert_eq!(honey_search(&mut since, |_, _| None), None);
        assert_eq!(since, 100);
    }
}

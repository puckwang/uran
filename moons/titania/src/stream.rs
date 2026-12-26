//! 即時更新 (docs/web/README.md「即時更新」)：每個分頁一條 SSE (`POST /api/stream`)；
//! titania 為所有分頁共用每個 topic 的抓取 ([`Hub`])，內容改變才推送。
//!
//! ```text
//! 串流 A ─┐ watch::Receiver           ┌─ topic `/api/agents?`：每 10 秒以 api::topic_snapshot 取一次
//! 串流 B ─┴──────────────────▶ Hub ───┼─ topic `/api/system?`
//!                                     └─ …  (沒有訂閱者時，下一次等待結束就停止)
//! ```

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::Bytes;
use hyper::body::Frame;
use serde::Deserialize;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};
use uran_web_proto::agents::Name;
use uran_web_proto::wire::MAX_HOSTS;
use uran_web_proto::{Invalid, json as pjson};

use crate::api::{self, App, Params};
use crate::checks;
use crate::routes::{self, Route};

/// 每個 topic 的抓取間隔 (取完後等待的時間)
pub const INTERVAL: Duration = Duration::from_secs(10);
/// 要人回應、有到期時間或正在看著進度的 topic 的抓取間隔 (core 只讀 Task List 或本機的檔案，成本低)
pub const FAST_INTERVAL: Duration = Duration::from_secs(3);

/// 對話的背景工作與輸出：每次在容器內執行一個指令
pub const JOBS_INTERVAL: Duration = Duration::from_secs(5);
/// GitLab 的 topic (要等 GitLab)：我的 GitLab、追蹤
pub const GITLAB_INTERVAL: Duration = Duration::from_secs(60);
/// topic 的抓取間隔：待核准、通知 (設了等待的代核准可取消)、待處理、任務、對話 (清單、事件、Thread、Artifact)、大廳、重啟的狀態用 [`FAST_INTERVAL`]，背景工作用 [`JOBS_INTERVAL`]，GitLab 用 [`GITLAB_INTERVAL`]，其他 [`INTERVAL`]
pub fn interval(route: Route) -> Duration {
    match route {
        Route::Approvals
        | Route::Notices
        | Route::Pending
        | Route::Tasks
        | Route::Chats
        | Route::ChatsEvents
        | Route::ChatsThreads
        | Route::ChatsArtifacts
        | Route::Schedules
        | Route::Flows
        | Route::FlowsRun
        | Route::Lobby
        | Route::SystemRestartStatus
        | Route::Hosts
        | Route::Confirmations
        | Route::Reviews => FAST_INTERVAL,
        Route::ChatsJobs | Route::ChatsJobLog => JOBS_INTERVAL,
        Route::GitLabMine | Route::GitLabWatchList => GITLAB_INTERVAL,
        _ => INTERVAL,
    }
}
/// 同時的串流上限
pub const MAX_STREAMS: usize = 16;
/// 每條串流的 topic 上限 (每台主機)
pub const MAX_TOPICS: usize = 32;
/// 所有串流合計的 topic 上限 (每台主機；相同的 topic 只算一個)
pub const MAX_HUB_TOPICS: usize = 64;
/// 重新驗證 session、檢查新資料的間隔
pub const CHECK: Duration = Duration::from_secs(1);
/// 沒有事件時送 `: ping` 的間隔：寫入失敗才知道瀏覽器已關閉連線 (HTTP/1.1 不會因對方關閉而通知)，
/// 所以每秒都寫，讓名額及早歸還
pub const PING: Duration = Duration::from_secs(1);
/// 送往瀏覽器的等待上限：瀏覽器不讀就結束串流
pub const SEND_TIMEOUT: Duration = Duration::from_secs(15);
/// 每條串流送往瀏覽器的佇列 (一個事件 3 段)
const QUEUE: usize = 12;
/// 每台主機同時進行的抓取上限：core 的 [`wire::MAX_INFLIGHT`] 至少留一半給使用者的請求 (寫入後全部重取時也一樣)
///
/// [`wire::MAX_INFLIGHT`]: uran_web_proto::wire::MAX_INFLIGHT
pub const MAX_FETCHES: usize = uran_web_proto::wire::MAX_INFLIGHT / 2;

/// 一份 topic 的資料：與同一時間 `GET <topic>` 的狀態碼、body 相同 (body 為一行 JSON)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub status: u16,
    pub body: Bytes,
}

/// 檢查過的 topic
#[derive(Debug, Clone)]
pub struct Topic {
    /// 請求中原樣的字串 (事件的 `topic`)
    pub raw: String,
    /// 加入的主機 (`/api/h/<主機>/…`)；`None` 為這一台
    pub host: Option<Name>,
    pub route: Route,
    pub query: Params,
    /// `路徑?正規化的參數`：共用抓取的 key
    pub key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StreamIn {
    topics: Vec<String>,
}

fn bad(reason: &'static str) -> Invalid {
    Invalid {
        field: "topics",
        reason,
    }
}

/// `{"topics": [...]}`：1..=[`MAX_TOPICS`] 個可訂閱的 GET API；查詢參數同該 API 的檢查。
/// 原樣字串不可重複；正規化後相同的共用一份抓取
pub fn parse(body: &[u8]) -> Result<Vec<Topic>, Invalid> {
    let input: StreamIn = pjson::parse(body).map_err(|e| Invalid {
        field: "",
        reason: e.reason,
    })?;
    if input.topics.is_empty() || input.topics.len() > MAX_TOPICS * (1 + MAX_HOSTS) {
        return Err(bad("1 to 32 topics for each host"));
    }
    let mut out: Vec<Topic> = Vec::with_capacity(input.topics.len());
    for raw in input.topics {
        let (path, query) = match raw.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (raw.as_str(), None),
        };
        let (host, path) = routes::split_host(path).ok_or(bad("not a streamable API"))?;
        // 路由白名單 (未解碼的原樣比對)；頁面、靜態檔、帶 ID 的 API 都不在可訂閱清單
        let route = routes::route(&path)
            .filter(|r| routes::is_api(&path) && r.streamable())
            .ok_or(bad("not a streamable API"))?;
        let keys = route.query_keys().ok_or(bad("not a streamable API"))?;
        let query = checks::query(query, keys).map_err(|e| bad(e.reason))?;
        let key = format!("{path}?{}", api::canonical_query(keys, &query));
        if out.iter().any(|t| t.raw == raw) {
            return Err(bad("duplicate topic"));
        }
        if out.iter().filter(|t| t.host == host).count() >= MAX_TOPICS {
            return Err(bad("1 to 32 topics for each host"));
        }
        out.push(Topic {
            raw: raw.clone(),
            host,
            route,
            query,
            key,
        });
    }
    Ok(out)
}

/// 抓到的資料與開始抓的時間 (內容相同的重取不更新時間)
#[derive(Debug)]
pub struct Fetched {
    pub snap: Snapshot,
    pub at: tokio::time::Instant,
}

type Slot = watch::Sender<Option<Arc<Fetched>>>;
type Sub = watch::Receiver<Option<Arc<Fetched>>>;

/// 所有串流共用的抓取
pub struct Hub {
    /// 每台主機的抓取；沒有 topic 的主機不留著
    hosts: Mutex<HashMap<Option<Name>, HostFeeds>>,
    streams: Arc<Semaphore>,
    /// 寫入成功後那一台加 1：它的 topic 立即重取 (抓取中收到的也不會漏掉)
    poke: watch::Sender<HashMap<Option<Name>, u64>>,
    /// 任一 topic 的資料改變時加 1：串流立即檢查並推送 (不等下一次 [`CHECK`])
    updated: watch::Sender<u64>,
}

/// 一台主機的 topic；一台很慢時不佔用其他台的名額
struct HostFeeds {
    /// 同時進行的抓取 ([`MAX_FETCHES`])
    fetches: Arc<Semaphore>,
    feeds: HashMap<String, Arc<Slot>>,
}

impl Default for HostFeeds {
    fn default() -> Self {
        Self {
            fetches: Arc::new(Semaphore::new(MAX_FETCHES)),
            feeds: HashMap::new(),
        }
    }
}

/// 串流或 topic 超過上限 (503)
#[derive(Debug, PartialEq, Eq)]
pub enum Full {
    Streams,
    Topics,
}

impl Default for Hub {
    fn default() -> Self {
        Self {
            hosts: Mutex::default(),
            streams: Arc::new(Semaphore::new(MAX_STREAMS)),
            poke: watch::channel(HashMap::new()).0,
            updated: watch::channel(0).0,
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Hub {
    /// 寫入成功：那一台的 topic 立即重取
    pub fn poke(&self, host: Option<&Name>) {
        // 只記正在抓取的主機
        if !lock(&self.hosts).contains_key(&host.cloned()) {
            return;
        }
        self.poke.send_modify(|m| {
            let n = m.entry(host.cloned()).or_default();
            *n = n.wrapping_add(1);
        });
    }

    /// 目前共用抓取中的 topic 數 (測試用)
    pub fn topics(&self) -> usize {
        lock(&self.hosts).values().map(|h| h.feeds.len()).sum()
    }

    /// 佔一條串流的名額
    pub fn stream_slot(&self) -> Result<OwnedSemaphorePermit, Full> {
        self.streams.clone().try_acquire_owned().map_err(|_| Full::Streams)
    }

    /// 訂閱 `topics`：沒有在抓的開始抓 (立即取第一次)；有一台超過 [`MAX_HUB_TOPICS`] 時全部不訂閱
    pub fn subscribe(&self, app: &Arc<App>, topics: &[Topic]) -> Result<Vec<Sub>, Full> {
        let mut hosts = lock(&self.hosts);
        if !fits(&hosts, topics) {
            // 沒有訂閱者、等著停止的先移除 (它的抓取醒來時發現已不在表中就停止)
            for h in hosts.values_mut() {
                h.feeds.retain(|_, slot| slot.receiver_count() > 0);
            }
            hosts.retain(|_, h| !h.feeds.is_empty());
            if !fits(&hosts, topics) {
                return Err(Full::Topics);
            }
        }
        Ok(topics
            .iter()
            .map(|t| {
                let host = hosts.entry(t.host.clone()).or_default();
                if let Some(slot) = host.feeds.get(&t.key) {
                    return slot.subscribe();
                }
                let slot = Arc::new(watch::channel(None).0);
                let rx = slot.subscribe();
                host.feeds.insert(t.key.clone(), slot.clone());
                tokio::spawn(feed(app.clone(), t.clone(), slot, host.fetches.clone()));
                rx
            })
            .collect())
    }
}

/// 加上 `topics` 後，每台都不超過 [`MAX_HUB_TOPICS`]，加入的主機不超過 [`MAX_HOSTS`]
fn fits(hosts: &HashMap<Option<Name>, HostFeeds>, topics: &[Topic]) -> bool {
    let mut new: HashMap<&Option<Name>, HashSet<&str>> = HashMap::new();
    for t in topics {
        let known = hosts.get(&t.host).is_some_and(|h| h.feeds.contains_key(&t.key));
        let keys = new.entry(&t.host).or_default();
        if !known {
            keys.insert(&t.key);
        }
    }
    let added = new.keys().filter(|h| !hosts.contains_key(**h)).count();
    hosts.len() + added <= 1 + MAX_HOSTS
        && new
            .iter()
            .all(|(h, keys)| hosts.get(*h).map_or(0, |f| f.feeds.len()) + keys.len() <= MAX_HUB_TOPICS)
}

/// 主機清單 (`GET /api/hosts`) 的兩份結果之間，由沒有連上變成連上的
fn reconnected(old: &Snapshot, new: &Snapshot) -> Vec<Name> {
    #[derive(Deserialize)]
    struct Row {
        name: Name,
        state: String,
    }
    let on = |s: &Snapshot| -> Option<HashSet<String>> {
        let rows: Vec<Row> = serde_json::from_slice(&s.body).ok()?;
        Some(
            rows.into_iter()
                .filter(|r| r.state == "connected")
                .map(|r| r.name.as_str().to_string())
                .collect(),
        )
    };
    let (Some(old), Some(new)) = (on(old), on(new)) else {
        return Vec::new();
    };
    new.difference(&old).filter_map(|n| Name::parse(n).ok()).collect()
}

/// 一個 topic 的抓取：取完等 [`interval`] (或寫入後立即)；等待結束時沒有訂閱者就停止
async fn feed(app: Arc<App>, topic: Topic, slot: Arc<Slot>, fetches: Arc<Semaphore>) {
    let mut poke = app.hub.poke.subscribe();
    let count = |m: &HashMap<Option<Name>, u64>| m.get(&topic.host).copied().unwrap_or(0);
    loop {
        let seen = count(&poke.borrow_and_update());
        let fetched = {
            let _fetch = fetches.acquire().await;
            let at = tokio::time::Instant::now();
            let snap = api::topic_snapshot(&app, topic.host.as_ref(), topic.route, &topic.query).await;
            Fetched { snap, at }
        };
        let mut back = Vec::new();
        let changed = slot.send_if_modified(|cur| {
            if cur.as_ref().is_some_and(|c| c.snap == fetched.snap) {
                return false;
            }
            if topic.route == Route::Hosts
                && topic.host.is_none()
                && let Some(old) = cur
            {
                back = reconnected(&old.snap, &fetched.snap);
            }
            *cur = Some(Arc::new(fetched));
            true
        });
        if changed {
            app.hub.updated.send_modify(|n| *n = n.wrapping_add(1));
        }
        // 重新連上的主機：它的 topic 立即重取，不等各自的間隔
        for host in &back {
            app.hub.poke(Some(host));
        }
        tokio::select! {
            _ = tokio::time::sleep(interval(topic.route)) => {}
            _ = poke.wait_for(|m| count(m) != seen) => {}
        }
        // 與 subscribe 在同一把鎖內判斷：不會刪掉剛被訂閱的
        let mut hosts = lock(&app.hub.hosts);
        if slot.receiver_count() == 0 {
            if let Some(h) = hosts.get_mut(&topic.host) {
                if h.feeds.get(&topic.key).is_some_and(|s| Arc::ptr_eq(s, &slot)) {
                    h.feeds.remove(&topic.key);
                }
                if h.feeds.is_empty() {
                    hosts.remove(&topic.host);
                    app.hub.poke.send_if_modified(|m| {
                        m.remove(&topic.host);
                        false
                    });
                }
            }
            return;
        }
    }
}

/// 一個 `data` 事件 (3 段：body 與其他串流共用，不複製)。`age` 為資料開始抓取至今的毫秒數
pub fn event(topic: &str, f: &Fetched) -> [Bytes; 3] {
    let topic = serde_json::to_string(topic).unwrap_or_else(|_| "\"\"".into());
    let age = f.at.elapsed().as_millis();
    let head = format!(
        "event: data\ndata: {{\"topic\":{topic},\"status\":{},\"age\":{age},\"body\":",
        f.snap.status
    );
    [Bytes::from(head), f.snap.body.clone(), Bytes::from_static(b"}\n\n")]
}

/// 保持連線的註解行
pub const PING_LINE: &[u8] = b": ping\n\n";

/// 串流的 body：從佇列取出的位元組依序送出；佇列的送出端結束時 body 結束
pub struct SseBody {
    rx: mpsc::Receiver<Bytes>,
}

impl hyper::body::Body for SseBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.rx.poll_recv(cx).map(|o| o.map(|b| Ok(Frame::data(b))))
    }
}

/// 開始一條串流：`valid` 每 [`CHECK`] 重新驗證一次 session (失效就結束)
pub fn open(
    app: Arc<App>,
    topics: Vec<Topic>,
    subs: Vec<Sub>,
    permit: OwnedSemaphorePermit,
    valid: impl Fn(&App) -> bool + Send + 'static,
) -> SseBody {
    let (tx, rx) = mpsc::channel::<Bytes>(QUEUE);
    tokio::spawn(async move {
        let _permit = permit;
        let mut subs: Vec<(String, Sub)> = topics.into_iter().map(|t| t.raw).zip(subs).collect();
        let send = |b: Bytes| {
            let tx = tx.clone();
            async move { matches!(tokio::time::timeout(SEND_TIMEOUT, tx.send(b)).await, Ok(Ok(()))) }
        };
        let mut last = tokio::time::Instant::now();
        let mut first = true;
        let mut tick = tokio::time::interval(CHECK);
        let mut updated = app.hub.updated.subscribe();
        loop {
            if !first {
                tokio::select! {
                    _ = tx.closed() => return,
                    _ = tick.tick() => {}
                    _ = updated.changed() => {}
                }
                if !valid(&app) {
                    return;
                }
            }
            for (raw, rx) in subs.iter_mut() {
                // 連上時送已有的資料，之後只送改變的
                if !first && !rx.has_changed().unwrap_or(false) {
                    continue;
                }
                let snap = rx.borrow_and_update().clone();
                if let Some(snap) = snap {
                    for part in event(raw, &snap) {
                        if !send(part).await {
                            return;
                        }
                    }
                    last = tokio::time::Instant::now();
                }
            }
            if first {
                first = false;
                tick.reset();
            }
            if last.elapsed() >= PING {
                if !send(Bytes::from_static(PING_LINE)).await {
                    return;
                }
                last = tokio::time::Instant::now();
            }
        }
    });
    SseBody { rx }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_hosts_that_came_back_are_fetched_again() {
        let snap = |status: u16, body: &'static str| Snapshot {
            status,
            body: Bytes::from_static(body.as_bytes()),
        };
        let names = |a: &Snapshot, b: &Snapshot| -> Vec<String> {
            reconnected(a, b).iter().map(|n| n.as_str().to_string()).collect()
        };
        let down = snap(
            200,
            r#"[{"name":"vm","state":"failed","why":"x"},{"name":"nas","state":"connected"}]"#,
        );
        let up = snap(
            200,
            r#"[{"name":"vm","state":"connected"},{"name":"nas","state":"connected"}]"#,
        );
        assert_eq!(names(&down, &up), ["vm"]);
        assert!(names(&up, &down).is_empty());
        assert!(names(&up, &up).is_empty());
        // 讀取失敗的結果看不出狀態：不重取
        assert!(names(&snap(504, r#"{"error":"x"}"#), &up).is_empty());
    }

    fn body(topics: &[&str]) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({ "topics": topics })).unwrap()
    }

    fn keys(topics: &[&str]) -> Result<Vec<String>, Invalid> {
        parse(&body(topics)).map(|v| v.into_iter().map(|t| t.key).collect())
    }

    #[test]
    fn topics_are_canonicalized() {
        assert_eq!(keys(&["/api/agents"]).unwrap(), ["/api/agents?"]);
        assert_eq!(keys(&["/api/agents?"]).unwrap(), ["/api/agents?"]);
        assert_eq!(
            keys(&["/api/logs?lines=100&service=egress"]).unwrap(),
            ["/api/logs?service=egress&lines=100"]
        );
        // 編碼變形得到同一個 key
        assert_eq!(
            keys(&["/api/logs?service=%65gress&lines=100"]).unwrap(),
            ["/api/logs?service=egress&lines=100"]
        );
        assert_eq!(
            keys(&["/api/audit/host?days=1&q=a b&category=main&origin=all&event=&page=1&size=50"]).unwrap(),
            ["/api/audit/host?days=1&q=a%20b&category=main&origin=all&event=&page=1&size=50"]
        );
        let t = parse(&body(&["/api/tasks?status=all&q=&agent="])).unwrap();
        assert_eq!(t[0].raw, "/api/tasks?status=all&q=&agent=");
        assert_eq!(t[0].route, Route::Tasks);
    }

    #[test]
    fn hosts_have_their_own_topics() {
        assert_eq!(
            keys(&["/api/agents", "/api/h/gpu/agents", "/api/h/nas/agents?"]).unwrap(),
            ["/api/agents?", "/api/agents?", "/api/agents?"]
        );
        let hosts: Vec<Option<String>> = parse(&body(&["/api/agents", "/api/h/gpu/agents"]))
            .unwrap()
            .into_iter()
            .map(|t| t.host.map(|h| h.as_str().to_string()))
            .collect();
        assert_eq!(hosts, [None, Some("gpu".into())]);
        for bad in [
            "/api/h/gpu/hosts",
            "/api/h/gpu/sessions",
            "/api/h/gpu/agents/detail?name=main",
            "/api/h/gpu/h/nas/agents",
            "/api/h/GPU/agents",
            "/api/h//agents",
            "/api/h/gpu/../agents",
            "/api/h/gpu/tasks",
        ] {
            assert!(keys(&[bad]).is_err(), "{bad}");
        }
        // 上限以每台計算
        let many = |host: &str, n: usize| -> Vec<String> {
            (0..n)
                .map(|i| format!("{host}/tasks?status=all&q={i}&agent="))
                .collect()
        };
        let mut t = many("/api", MAX_TOPICS);
        t.extend(many("/api/h/gpu", MAX_TOPICS));
        let refs =
            |t: &[String]| -> Result<Vec<String>, Invalid> { keys(&t.iter().map(String::as_str).collect::<Vec<_>>()) };
        assert_eq!(refs(&t).unwrap().len(), 2 * MAX_TOPICS);
        t.extend(many("/api/h/nas", MAX_TOPICS + 1));
        assert!(refs(&t).is_err());
    }

    #[test]
    fn each_host_has_its_own_topic_limit() {
        let topics = |host: &str, n: usize| -> Vec<Topic> {
            let t: Vec<String> = (0..n)
                .map(|i| format!("{host}/tasks?status=all&q={i}&agent="))
                .collect();
            t.chunks(MAX_TOPICS)
                .flat_map(|c| parse(&body(&c.iter().map(String::as_str).collect::<Vec<_>>())).unwrap())
                .collect()
        };
        let mut hosts = HashMap::new();
        let mut full = HostFeeds::default();
        for t in topics("/api/h/gpu", MAX_HUB_TOPICS) {
            full.feeds.insert(t.key, Arc::new(watch::channel(None).0));
        }
        hosts.insert(Some(Name::parse("gpu").unwrap()), full);
        assert!(fits(&hosts, &topics("/api/h/gpu", 3)), "already shared");
        assert!(!fits(&hosts, &topics("/api/h/gpu", MAX_HUB_TOPICS + 1)));
        assert!(fits(&hosts, &topics("/api", MAX_HUB_TOPICS)));
        assert!(!fits(&hosts, &topics("/api", MAX_HUB_TOPICS + 1)));
        // 主機數的上限
        for i in 0..MAX_HOSTS {
            hosts.insert(Some(Name::parse(&format!("h{i}")).unwrap()), HostFeeds::default());
        }
        assert!(!fits(&hosts, &topics("/api", 1)));
        assert!(fits(&hosts, &topics("/api/h/h1", 1)));
    }

    #[test]
    fn only_streamable_get_apis_are_accepted() {
        for bad in [
            "/api/sessions", // 依 session 而不同
            "/api/session",
            "/api/agents/detail?name=main", // 不是會自動更新的資料
            "/api/settings/secrets",
            "/api/settings/config",
            "/api/settings/migrations/apply", // POST
            "/api/db/pair/act",
            "/api/audit/records?kind=hosts&days=1&q=&agent=&page=1&size=100",
            "/api/audit/summary?days=1",
            "/api/learn/review",
            "/api/tasks/7/events", // 帶 ID
            "/api/tasks/7/cancel", // POST
            "/api/logout",
            "/api/stream",
            "/api/login",
            "/api/AGENTS",   // 大小寫
            "/api/agents/",  // 尾斜線
            "/api/%61gents", // 路徑編碼
            "/api//agents",
            "/api/../api/agents", // 路徑穿越
            "/api/agents#x",
            "/", // 頁面
            "/assets/index.js",
            "https://evil.example/api/agents", // absolute
            "//evil.example/api/agents",
            "api/agents",
            "",
            "/api/agents\n",
            "/api/agents?x=1",                      // 未知參數
            "/api/tasks",                           // 缺參數
            "/api/tasks?status=open&status=all&q=", // 重複參數
            "/api/tasks?status=open&agent=",        // 缺關鍵字
            "/api/tasks?status=open&q=",            // 缺 Agent
            "/api/tasks?status=%zz&q=&agent=",      // 編碼錯誤
            "/api/logs?service=egress",
        ] {
            let e = parse(&body(&[bad])).expect_err(bad);
            assert_eq!(e.field, "topics", "{bad}");
        }
    }

    #[test]
    fn counts_duplicates_and_structure() {
        assert_eq!(parse(&body(&[])).unwrap_err().field, "topics");
        let many: Vec<String> = (0..33)
            .map(|i| format!("/api/logs?service=egress&lines={}", i + 1))
            .collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(parse(&body(&many)).unwrap_err().field, "topics");
        assert_eq!(parse(&body(&many[..32])).unwrap().len(), 32);
        // 原樣重複
        let e = parse(&body(&["/api/agents", "/api/agents"])).unwrap_err();
        assert_eq!(e.reason, "duplicate topic");
        // 正規化後相同：各自的 topic，同一份抓取
        let t = parse(&body(&[
            "/api/logs?service=egress&lines=100",
            "/api/logs?lines=100&service=egress",
        ]))
        .unwrap();
        assert_eq!(t[0].key, t[1].key);
        assert_ne!(t[0].raw, t[1].raw);
        assert_eq!(parse(&body(&["/api/agents", "/api/agents?"])).unwrap().len(), 2);
        // 結構：未知欄位、重複的 key、型別、不是物件
        for raw in [
            &br#"{"topics":["/api/agents"],"x":1}"#[..],
            br#"{"topics":["/api/agents"],"topics":["/api/system"]}"#,
            br#"{"topics":"/api/agents"}"#,
            br#"{"topics":[1]}"#,
            br#"{"topics":[null]}"#,
            br#"[["/api/agents"]]"#,
            br#"{}"#,
            b"\xEF\xBB\xBF{\"topics\":[\"/api/agents\"]}",
        ] {
            assert!(parse(raw).is_err(), "{}", String::from_utf8_lossy(raw));
        }
    }

    #[test]
    fn gitlab_topics_are_fetched_every_60_seconds() {
        for r in [Route::GitLabMine, Route::GitLabWatchList] {
            assert!(r.streamable());
            assert_eq!(interval(r), Duration::from_secs(60), "{r:?}");
        }
        assert!(
            !Route::GitLabList.streamable() && !Route::GitLabItem.streamable() && !Route::GitLabMilestones.streamable()
        );
        assert!(parse(br#"{"topics":["/api/gitlab/mine?tab=review"]}"#).is_ok());
        assert!(parse(br#"{"topics":["/api/gitlab/mine?tab=review&x=1"]}"#).is_err());
    }

    #[test]
    fn fast_topics_are_fetched_every_3_seconds() {
        let fast = [
            Route::Approvals,
            Route::Notices,
            Route::Pending,
            Route::Tasks,
            Route::Chats,
            Route::ChatsEvents,
            Route::ChatsThreads,
            Route::ChatsArtifacts,
            Route::Schedules,
            Route::Flows,
            Route::FlowsRun,
            Route::Lobby,
            Route::SystemRestartStatus,
            Route::Confirmations,
            Route::Reviews,
        ];
        for r in fast {
            assert!(r.streamable());
            assert_eq!(interval(r), Duration::from_secs(3), "{r:?}");
        }
        for r in [
            Route::Overview,
            Route::Agents,
            Route::AgentsUsage,
            Route::System,
            Route::Auto,
            Route::Environments,
            Route::Forwards,
            Route::ForwardPorts,
            Route::Mirrors,
            Route::Cleanup,
            Route::Quota,
            Route::Learn,
            Route::Dashboard,
            Route::Logs,
            Route::AuditHost,
            Route::Terms,
            Route::Usage,
            Route::UsageSession,
            Route::DbPair,
            Route::Migrations,
            Route::AgentRemoteChat,
        ] {
            assert!(r.streamable());
            assert_eq!(interval(r), Duration::from_secs(10), "{r:?}");
        }
    }

    #[test]
    fn events_are_one_line_of_json() {
        let f = Fetched {
            snap: Snapshot {
                status: 200,
                body: Bytes::from_static(br#"{"a":"x\ny"}"#),
            },
            at: tokio::time::Instant::now() - Duration::from_millis(1234),
        };
        let parts = event("/api/agents?\"\n", &f);
        // body 不複製
        assert_eq!(parts[1].as_ptr(), f.snap.body.as_ptr());
        let e = parts.concat();
        let text = std::str::from_utf8(&e).unwrap();
        let mut lines = text.split('\n');
        assert_eq!(lines.next(), Some("event: data"));
        let data = lines.next().unwrap().strip_prefix("data: ").unwrap();
        let v: serde_json::Value = serde_json::from_str(data).unwrap();
        assert_eq!(v["topic"], "/api/agents?\"\n");
        assert_eq!(v["status"], 200);
        let age = v["age"].as_u64().unwrap();
        assert!((1234..2234).contains(&age), "{age}");
        assert_eq!(v["body"]["a"], "x\ny");
        assert_eq!(lines.collect::<Vec<_>>(), ["", ""]);
    }
}

//! 瀏覽器畫面 (`chats.browser`，`docs/web/chats.md`「瀏覽器畫面」)：使用者打開時，把這段對話的 Agent 正在用的
//! Chromium 畫面從容器傳到 WebUI；沒有打開時容器內沒有程式在讀。
//!
//! 每段對話一個 `exec -i <容器> node /opt/uran/browser-view.cjs <session>`，逐行輸出畫面，這裡只留最新的一張。
//! WebUI 每次輪詢就往它的 stdin 寫一行 (空的，或使用者選的分頁)；10 秒沒有輪詢它自己結束。
//!
//! 接手 (`chats.browser_hold`)：容器內的程式停住操作這個瀏覽器的 Playwright，再把使用者的滑鼠與鍵盤
//! (`chats.browser_input`) 送給畫面上的分頁。輸入的內容可能是密碼：不寫稽核、log 與對話，錯誤訊息也不帶。
//!
//! 畫面由容器提供 (不可信)：只收 JPEG，大小與寬高有上限，不存檔，也不寫進對話。

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::json;
use uran_web_proto::Username;
use uran_web_proto::chats::{BrowserHold, BrowserInput, BrowserRead, BrowserTab, BrowserView, is_tab_id};

use super::web::{OpResult, audit_first, internal, to_value};
use super::{Context, agent, chat_images};
use crate::config::Config;
use crate::error::Result;
use crate::home::Home;
use crate::tasks::Store;

/// image 內 root 擁有的程式 (絕對路徑：不經 agent 可寫的 PATH)
const PROGRAM: [&str; 2] = ["/usr/local/bin/node", "/opt/uran/browser-view.cjs"];
/// 同時觀看的對話
const MAX_VIEWERS: usize = 4;
/// 這麼久沒有輪詢就是已關閉 (容器內的程式還沒結束)：名額可以讓出
const CLOSED: Duration = Duration::from_secs(3);
/// 一行的上限：畫面加上網址、標題仍放得進控制通道的一行
const MAX_FRAME_LINE: u64 = 960 * 1024;
const MAX_SIDE: u32 = 4096;
/// 網址、標題顯示的字數與分頁數
const MAX_TEXT: usize = 200;
const MAX_TABS: usize = 20;
/// 結束後 (容器沒在執行、舊的 image) 隔多久才再試
const RETRY: Duration = Duration::from_secs(3);
/// 還沒寫進容器的行數：容器內的程式不讀時，滿了就結束它
const MAX_QUEUE: usize = 128;
/// 你按「接手」後，容器要在這麼久以內回報已接手
const GRANT: Duration = Duration::from_secs(10);

/// 容器輸出的一行
#[derive(Deserialize)]
struct Line {
    open: bool,
    #[serde(default)]
    tabs: Vec<BrowserTab>,
    #[serde(default)]
    shown: String,
    #[serde(default)]
    picked: bool,
    #[serde(default)]
    held: bool,
    #[serde(default)]
    holdable: bool,
    /// 沒有時只有分頁變了，畫面不變
    #[serde(default)]
    data: Option<String>,
}

struct Viewer {
    session: String,
    started: Instant,
    /// 最近一次輪詢
    read: Instant,
    /// 由另一個 thread 寫進容器：它不讀時不會卡住其他對話
    stdin: SyncSender<String>,
    child: Arc<Mutex<Child>>,
    latest: Arc<Mutex<BrowserView>>,
    ended: Arc<std::sync::atomic::AtomicBool>,
    /// 你按了「接手」、容器還沒回報：沒有它時不認容器說的已接手 (容器的輸出不可信)
    grant: Arc<Mutex<Option<Instant>>>,
    returned: Returned,
}

/// 接手結束時呼叫 (使用者交還，或畫面、瀏覽器、回合先結束)
type Returned = Arc<dyn Fn() + Send + Sync>;

impl Viewer {
    fn write(&self, line: String) -> std::result::Result<(), String> {
        self.stdin.try_send(line).map_err(|_| {
            let _ = lock(&self.child).kill();
            "the browser view ended".to_string()
        })
    }
}

static VIEWERS: Mutex<BTreeMap<String, Viewer>> = Mutex::new(BTreeMap::new());
/// 使用者選的分頁 (對話 → session、分頁)：容器內的程式重新啟動時再送一次。只留最近的幾段
static PICKS: Mutex<BTreeMap<String, (String, String)>> = Mutex::new(BTreeMap::new());
const MAX_PICKS: usize = 64;
/// 畫面的編號：不分對話遞增，換了程式也不會重複。從 2 開始：`after` 為 1 表示還沒有畫面
static SEQ: AtomicU64 = AtomicU64::new(2);

/// `agent.browser_view` 關著時拒絕；設定讀不到時也拒絕
pub(super) fn require(home: &Home) -> std::result::Result<(), String> {
    match Config::load_readonly(home) {
        Ok(c) if c.agent.browser_view => Ok(()),
        Ok(_) => Err(OFF.into()),
        Err(_) => Err("settings.toml cannot be read".into()),
    }
}

/// WebUI 以這段文字顯示中文 (`lib/coreText.ts`)
const OFF: &str = "the browser view is turned off (agent.browser_view)";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 沒有標題的頁面，Chromium 以網址 (含參數，可能解碼過) 當標題：第一個詞有 `/` 的當成網址，去掉參數
fn tab_title(t: &BrowserTab) -> &str {
    let first = t.title.split_whitespace().next().unwrap_or_default();
    if !first.contains('/') {
        return &t.title;
    }
    let title = t.title.split(['?', '#']).next().unwrap_or_default();
    if t.url.contains(title) { "" } else { title }
}

/// 一行 → 要給 WebUI 的畫面；格式、類型或大小不符時為 `None`。`last` 是上一張：只有分頁變了時沿用它的畫面
fn parse(line: &[u8], last: &BrowserView) -> Option<BrowserView> {
    let l: Line = serde_json::from_slice(line).ok()?;
    if !l.open {
        return Some(BrowserView {
            seq: SEQ.fetch_add(1, Ordering::Relaxed),
            ..BrowserView::default()
        });
    }
    if !is_tab_id(&l.shown) {
        return None;
    }
    let cut = |s: &str| s.chars().take(MAX_TEXT).collect::<String>();
    let tabs = l
        .tabs
        .iter()
        .filter(|t| is_tab_id(&t.id))
        .take(MAX_TABS)
        .map(|t| BrowserTab {
            id: t.id.clone(),
            // 參數可能帶 token：不送到 WebUI
            url: cut(t.url.split(['?', '#']).next().unwrap_or_default()),
            title: cut(tab_title(t)),
        })
        .collect();
    let Some(data) = l.data else {
        return last.open.then(|| BrowserView {
            tabs,
            picked: l.picked,
            held: l.held,
            holdable: l.holdable,
            ..last.clone()
        });
    };
    let bytes = crate::tls::base64_decode(&data)?;
    let (_, width, height) =
        chat_images::sniff(&bytes).filter(|(mime, w, h)| *mime == "image/jpeg" && *w <= MAX_SIDE && *h <= MAX_SIDE)?;
    Some(BrowserView {
        seq: SEQ.fetch_add(1, Ordering::Relaxed),
        open: true,
        tabs,
        shown: l.shown,
        picked: l.picked,
        held: l.held,
        holdable: l.holdable,
        width,
        height,
        data: Some(crate::sanitize::base64(&bytes)),
    })
}

fn start(mut cmd: Command, session: &str, returned: impl Fn() + Send + Sync + 'static) -> std::io::Result<Viewer> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut pipe = child.stdin.take().expect("piped");
    let (stdin, lines) = sync_channel::<String>(MAX_QUEUE);
    std::thread::spawn(move || {
        for line in lines {
            if pipe.write_all(line.as_bytes()).and_then(|()| pipe.flush()).is_err() {
                break;
            }
        }
    });
    let mut out = BufReader::new(child.stdout.take().expect("piped"));
    let latest = Arc::new(Mutex::new(BrowserView::default()));
    let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let child = Arc::new(Mutex::new(child));
    let grant = Arc::new(Mutex::new(None::<Instant>));
    let returned: Returned = Arc::new(returned);
    let (to, done, exec, granted, over) = (
        latest.clone(),
        ended.clone(),
        child.clone(),
        grant.clone(),
        returned.clone(),
    );
    std::thread::spawn(move || {
        let mut line = Vec::new();
        loop {
            line.clear();
            match (&mut out).take(MAX_FRAME_LINE).read_until(b'\n', &mut line) {
                // 結束，或一行超過上限 (沒有換行)
                Ok(_) if line.last() != Some(&b'\n') => break,
                Err(_) => break,
                Ok(_) => {}
            }
            let last = lock(&to).clone();
            let Some(mut v) = parse(&line, &last) else { continue };
            // 解析時你可能剛按了交還：以現在的為準
            let mut now = lock(&to);
            v.held = v.held && (now.held || lock(&granted).take().is_some_and(|t| t.elapsed() < GRANT));
            let ended = now.held && !v.held;
            *now = v;
            drop(now);
            if ended {
                over();
            }
        }
        let mut exec = lock(&exec);
        let _ = exec.kill();
        let _ = exec.wait();
        drop(exec);
        let last = std::mem::replace(
            &mut *lock(&to),
            BrowserView {
                seq: SEQ.fetch_add(1, Ordering::Relaxed),
                ..BrowserView::default()
            },
        );
        done.store(true, Ordering::Relaxed);
        if last.held {
            over();
        }
    });
    Ok(Viewer {
        session: session.to_string(),
        started: Instant::now(),
        read: Instant::now(),
        stdin,
        child,
        latest,
        ended,
        grant,
        returned,
    })
}

fn command(ctx: &Context, env: &str, session: &str) -> Result<Command> {
    let mut cmd = ctx.engine()?.cli();
    cmd.args(["exec", "-i", &crate::agents::container(env)])
        .args(PROGRAM)
        .arg(session);
    Ok(cmd)
}

fn remember(id: &str, session: &str, tab: &str) {
    let mut picks = lock(&PICKS);
    picks.remove(id);
    if tab != "latest" {
        if picks.len() >= MAX_PICKS {
            picks.clear();
        }
        picks.insert(id.to_string(), (session.to_string(), tab.to_string()));
    }
}

/// 這個 session 選過的分頁；沒有時為空
fn remembered(id: &str, session: &str) -> String {
    lock(&PICKS)
        .get(id)
        .filter(|(s, _)| s == session)
        .map_or(String::new(), |(_, tab)| tab.clone())
}

/// 最新的畫面；`after` 之後沒有新的時不帶內容
pub(super) fn read(ctx: &Context, a: &BrowserRead) -> OpResult {
    // 正在看的不再輪詢，容器內的程式隨後自己結束
    require(&ctx.home)?;
    let store = Store::open(&ctx.home).map_err(internal)?;
    let id = a.id.as_str();
    let chat = store
        .chat(id)
        .map_err(internal)?
        .ok_or_else(|| format!("chat {id} does not exist"))?;
    let Some((session, _)) = store
        .chat_last_session(id)
        .map_err(internal)?
        .filter(|(s, _)| agent::valid_session(s))
    else {
        return to_value(BrowserView::default());
    };
    if let Some(tab) = &a.tab {
        remember(id, &session, tab.as_str());
    }
    let mut all = lock(&VIEWERS);
    all.retain(|k, v| k == id || !v.ended.load(Ordering::Relaxed));
    // 新的回合是新的 session：換一個
    let stale = all
        .get(id)
        .is_none_or(|v| v.session != session || (v.ended.load(Ordering::Relaxed) && v.started.elapsed() >= RETRY));
    let mut pick = a.tab.as_ref().map_or(String::new(), |t| t.as_str().to_string());
    if stale {
        pick = remembered(id, &session);
        all.remove(id);
        if all.len() >= MAX_VIEWERS {
            // 移除時關閉它的 stdin，容器內的程式隨之結束
            all.retain(|_, v| v.read.elapsed() < CLOSED);
        }
        if all.len() >= MAX_VIEWERS {
            return Err(format!("{MAX_VIEWERS} browser views are already open; close one first"));
        }
        let (home, chat_id) = (ctx.home.clone(), id.to_string());
        let returned = move || {
            if let Ok(a) = crate::audit::Audit::open_host(&home.root) {
                a.record("chat", json!({"action": "browser_return", "chat": chat_id}));
            }
        };
        let v = start(
            command(ctx, &chat.environment, &session).map_err(internal)?,
            &session,
            returned,
        )
        .map_err(|e| internal(crate::error::Error::io("exec", e)))?;
        all.insert(id.to_string(), v);
    }
    let v = all.get_mut(id).ok_or("the browser view ended")?;
    v.read = Instant::now();
    // 滿了就會結束，下一次輪詢看得到
    let _ = v.write(format!("{pick}\n"));
    let latest = lock(&v.latest);
    let mut view = BrowserView {
        data: None,
        ..latest.clone()
    };
    if view.seq != a.after.get() {
        view.data = latest.data.clone();
    }
    drop(latest);
    to_value(view)
}

/// 使用者正在接手這個 session 的瀏覽器
pub(super) fn held(session: &str) -> bool {
    lock(&VIEWERS)
        .values()
        .any(|v| v.session == session && lock(&v.latest).held)
}

/// 正在看的畫面
fn viewing<T>(id: &str, f: impl FnOnce(&Viewer) -> std::result::Result<T, String>) -> std::result::Result<T, String> {
    let all = lock(&VIEWERS);
    let v = all.get(id).filter(|v| !v.ended.load(Ordering::Relaxed));
    f(v.ok_or("the browser view is not open")?)
}

/// 接手或交還。接手要等容器回報 `held`；交還立即生效，不等容器
pub(super) fn hold(ctx: &Context, actor: &Username, a: &BrowserHold) -> OpResult {
    let id = a.id.as_str();
    if !a.hold {
        return viewing(id, give_back).map(|()| json!({}));
    }
    require(&ctx.home)?;
    let can = |v: &Viewer| {
        if lock(&v.latest).holdable {
            Ok(())
        } else {
            Err("this browser cannot be taken over: the program driving it was not found".to_string())
        }
    };
    // 不能接手的不寫稽核
    viewing(id, can)?;
    audit_first(
        ctx,
        "chat",
        Some(actor),
        json!({"action": "browser_hold", "chat": id, "loosening": true}),
    )?;
    viewing(id, |v| can(v).and_then(|()| take_over(v)))?;
    Ok(json!({}))
}

fn take_over(v: &Viewer) -> std::result::Result<(), String> {
    *lock(&v.grant) = Some(Instant::now());
    v.write(format!("{}\n", json!({"hold": true})))
}

fn give_back(v: &Viewer) -> std::result::Result<(), String> {
    let mut now = lock(&v.latest);
    *lock(&v.grant) = None;
    let was = std::mem::take(&mut now.held);
    drop(now);
    if was {
        (v.returned)();
    }
    v.write(format!("{}\n", json!({"hold": false})))
}

/// 接手時的操作
pub(super) fn input(ctx: &Context, a: &BrowserInput) -> OpResult {
    require(&ctx.home)?;
    let line = serde_json::to_string(&json!({"tab": a.tab, "input": a.events})).map_err(|_| "invalid input")?;
    viewing(a.id.as_str(), |v| {
        if !lock(&v.latest).held {
            return Err("take over the browser first".into());
        }
        v.write(format!("{line}\n"))
    })?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 64×48 的 JPEG (只有檔頭到 SOF)
    const JPEG: &[u8] = &[
        0xff, 0xd8, 0xff, 0xc0, 0, 17, 8, 0, 48, 0, 64, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1,
    ];

    const TAB: &str = "8D6F0A3C5E7B9124D0C1E2F3A4B5C6D7";

    fn parse(line: &[u8]) -> Option<BrowserView> {
        super::parse(line, &BrowserView::default())
    }

    fn line(data: &[u8]) -> Vec<u8> {
        serde_json::to_vec(
            &serde_json::json!({"open": true, "shown": TAB, "data": crate::sanitize::base64(data),
            "tabs": [{"id": TAB, "url": "http://localhost:3000/a?token=x#y", "title": "t"}]}),
        )
        .unwrap()
    }

    #[test]
    fn accepts_only_small_jpeg_frames() {
        let v = parse(&line(JPEG)).unwrap();
        assert_eq!((v.width, v.height, v.tabs.len(), v.open), (64, 48, 1, true));
        let v2 = super::parse(
            format!(
                r#"{{"open":true,"shown":"{TAB}","tabs":[{{"id":"{TAB}","url":"http://a/?token=x","title":"a/?token=x"}}]}}"#
            )
            .as_bytes(),
            &v,
        );
        let v2 = v2.unwrap();
        assert_eq!((v2.tabs[0].url.as_str(), v2.tabs[0].title.as_str()), ("http://a/", ""));
        for (url, title, want) in [
            ("http://a/", "a/?q=長的&token=x", "a/"),
            ("https://a/%E4%B8%AD?token=x", "https://a/中?token=x", "https://a/中"),
            ("http://a/", "a/我的 頁?q=b c&token=x", "a/我的 頁"),
            ("http://a/", "要買嗎? 購物車 #3", "要買嗎? 購物車 #3"),
            ("http://a/", "購物車", "購物車"),
        ] {
            let t = BrowserTab {
                id: TAB.into(),
                url: url.into(),
                title: title.into(),
            };
            assert_eq!(tab_title(&t), if url.contains(want) { "" } else { want });
        }
        // 參數不離開 core
        assert_eq!(v.tabs[0].url, "http://localhost:3000/a");
        assert_eq!(v.data.as_deref(), Some(crate::sanitize::base64(JPEG).as_str()));
        assert!(!parse(b"{\"open\":false}").unwrap().open);
        // 寬 4097
        let mut wide = JPEG.to_vec();
        (wide[9], wide[10]) = (0x10, 0x01);
        assert!(parse(&line(&wide)).is_none());
        for bad in [
            &b"<svg onload=alert(1)>"[..],
            b"\x89PNG\r\n\x1a\n",
            b"GIF89a",
            b"\xff\xd8\xff",
        ] {
            assert!(parse(&line(bad)).is_none(), "{bad:?}");
        }
        let bad = |shown: &str, data: &str| {
            serde_json::to_vec(&serde_json::json!({"open": true, "shown": shown, "data": data})).unwrap()
        };
        assert!(parse(&bad(TAB, "\"><script>")).is_none());
        assert!(parse(&bad("../x", &crate::sanitize::base64(JPEG))).is_none());
        assert!(parse(b"not json").is_none());
    }

    /// 選的分頁記到同一個 session 結束；選最新就忘記
    #[test]
    fn a_picked_tab_survives_a_restart_of_the_view() {
        remember("c1", "s1", TAB);
        assert_eq!(remembered("c1", "s1"), TAB);
        assert_eq!(remembered("c1", "s2"), "");
        remember("c1", "s1", "latest");
        assert_eq!(remembered("c1", "s1"), "");
        for i in 0..200 {
            remember(&format!("c{i}"), "s", TAB);
        }
        assert!(lock(&PICKS).len() <= MAX_PICKS);
    }

    /// 只有分頁變了：沿用畫面與編號；分頁數、id 與字數有上限
    #[test]
    fn tab_changes_keep_the_frame() {
        let last = parse(&line(JPEG)).unwrap();
        let tabs: Vec<_> = (0..30)
            .map(|i| serde_json::json!({"id": format!("{i:032X}"), "url": "u", "title": "長".repeat(900)}))
            .chain([serde_json::json!({"id": "x", "url": "", "title": ""})])
            .collect();
        let l = serde_json::to_vec(&serde_json::json!({"open": true, "shown": TAB, "picked": true, "tabs": tabs}));
        let l = l.unwrap();
        let v = super::parse(&l, &last).unwrap();
        assert_eq!((v.seq, &v.data, v.picked), (last.seq, &last.data, true));
        assert_eq!((v.tabs.len(), v.tabs[0].title.chars().count()), (MAX_TABS, MAX_TEXT));
        // 還沒有畫面時不顯示
        assert!(parse(&l).is_none());
    }

    /// 收到什麼就輸出什麼的「容器」：以 `write` 送它要回報的內容
    fn echo() -> (Viewer, Arc<AtomicU64>) {
        let n = Arc::new(AtomicU64::new(0));
        let count = n.clone();
        let v = start(Command::new("cat"), "0123456789abcdef", move || {
            count.fetch_add(1, Ordering::Relaxed);
        });
        (v.unwrap(), n)
    }

    /// 容器回報 `held`，等 core 讀到
    fn report(v: &Viewer, held: bool) -> bool {
        let mut l: serde_json::Value = serde_json::from_slice(&line(JPEG)).unwrap();
        l["held"] = held.into();
        l["holdable"] = true.into();
        let seq = lock(&v.latest).seq;
        v.write(format!("{l}\n")).unwrap();
        wait(|| lock(&v.latest).seq != seq);
        lock(&v.latest).held
    }

    fn wait(done: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < until, "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 容器自己說已接手的不算：要使用者按過接手，而且每按一次只算一次；結束時一定記到
    #[test]
    fn only_the_user_starts_a_takeover_and_its_end_is_always_reported() {
        let (v, ended) = echo();
        let n = || ended.load(Ordering::Relaxed);
        for held in [true, false, true, false] {
            assert!(!report(&v, held));
        }
        assert_eq!(n(), 0);
        // 按了接手：容器回報後才算
        take_over(&v).unwrap();
        assert!(!report(&v, false));
        assert!(report(&v, true) && report(&v, true));
        // 容器回報結束後不能自己再開始
        assert!(!report(&v, false));
        wait(|| n() == 1);
        assert!(!report(&v, true));
        // 你按了交還：立即生效，容器說還在接手也不算
        take_over(&v).unwrap();
        assert!(report(&v, true));
        give_back(&v).unwrap();
        assert_eq!(n(), 2);
        assert!(!report(&v, true));
        // 太久以前按的不算
        *lock(&v.grant) = Instant::now().checked_sub(GRANT);
        assert!(!report(&v, true));
        // 接手中程式就結束
        take_over(&v).unwrap();
        assert!(report(&v, true));
        let _ = lock(&v.child).kill();
        wait(|| v.ended.load(Ordering::Relaxed) && n() == 3);
    }

    /// 容器內的程式不讀：不卡住，滿了就結束
    #[test]
    fn a_stuck_program_is_ended_without_blocking() {
        let mut cmd = Command::new("sleep");
        cmd.arg("60");
        let v = start(cmd, "0123456789abcdef", || {}).unwrap();
        let begin = Instant::now();
        let big = "x".repeat(64 * 1024);
        assert!((0..MAX_QUEUE + 8).any(|_| v.write(big.clone()).is_err()));
        wait(|| v.ended.load(Ordering::Relaxed));
        assert!(begin.elapsed() < Duration::from_secs(10));
    }

    /// 沒有打開、不能接手或沒有接手時都不送
    #[test]
    fn input_needs_a_takeover() {
        let t = tempfile::tempdir().unwrap();
        let home = Home::open_at(&t.path().join("u")).unwrap();
        let ctx = Context::for_test(home, Config::default());
        let id = "0f8fad5b-d9cb-469f-a165-70867728950f";
        let input: BrowserInput =
            serde_json::from_value(json!({"id": id, "tab": TAB, "events": [{"type": "text", "text": "hunter2"}]}))
                .unwrap();
        assert_eq!(super::input(&ctx, &input).unwrap_err(), "the browser view is not open");
        let (mut v, _) = echo();
        v.session = "00000000000000aa".into();
        lock(&VIEWERS).insert(id.into(), v);
        assert_eq!(super::input(&ctx, &input).unwrap_err(), "take over the browser first");
        assert!(!held("00000000000000aa"));
        lock(&lock(&VIEWERS)[id].latest).held = true;
        assert!(super::input(&ctx, &input).is_ok());
        assert!(held("00000000000000aa") && !held("00000000000000ab"));
        // 關掉瀏覽器畫面：已經接手的也不能再操作、不能再接手，只能交還；設定讀不到時相同
        let user = Username::try_from("uran".to_string()).unwrap();
        let hold = |on: bool| -> BrowserHold { serde_json::from_value(json!({"id": id, "hold": on})).unwrap() };
        let look: BrowserRead = serde_json::from_value(json!({"id": id, "after": 1})).unwrap();
        let mut off = Config::default();
        off.agent.browser_view = false;
        off.save(&ctx.home).unwrap();
        for why in [OFF, "settings.toml cannot be read"] {
            assert_eq!(super::input(&ctx, &input).unwrap_err(), why);
            assert_eq!(super::hold(&ctx, &user, &hold(true)).unwrap_err(), why);
            assert_eq!(super::read(&ctx, &look).unwrap_err(), why);
            std::fs::write(ctx.home.path(crate::home::SETTINGS), "not toml [").unwrap();
        }
        assert!(super::hold(&ctx, &user, &hold(false)).is_ok() && !held("00000000000000aa"));
        lock(&VIEWERS).remove(id);
    }

    #[test]
    fn keeps_the_latest_frame_and_ends_with_the_program() {
        let mut cmd = Command::new("/bin/sh");
        let l = String::from_utf8(line(JPEG)).unwrap();
        cmd.args([
            "-c",
            "read -r _; echo garbage; printf '%s\\n' \"$1\"; read -r _",
            "sh",
            &l,
        ]);
        let v = start(cmd, "0123456789abcdef", || {}).unwrap();
        assert!(!lock(&v.latest).open);
        v.write("\n".into()).unwrap();
        let wait = |what: &str, ok: &dyn Fn() -> bool| {
            let t = Instant::now();
            while !ok() {
                assert!(t.elapsed() < Duration::from_secs(10), "{what}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait("frame", &|| lock(&v.latest).open);
        let seq = lock(&v.latest).seq;
        v.write("\n".into()).unwrap();
        wait("end", &|| v.ended.load(Ordering::Relaxed));
        // 結束後不留著舊畫面，編號仍往前
        assert!(!lock(&v.latest).open && lock(&v.latest).seq > seq);
    }

    /// 一行超過上限：不繼續累積，結束程式
    #[test]
    fn an_endless_line_ends_the_view() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "exec head -c 3000000 /dev/zero"]);
        let v = start(cmd, "0123456789abcdef", || {}).unwrap();
        let t = Instant::now();
        while !v.ended.load(Ordering::Relaxed) {
            assert!(t.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(lock(&v.latest).data.is_none());
    }
}

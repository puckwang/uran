//! 瀏覽器畫面 (`chats.browser`，`docs/web/chats.md`「瀏覽器畫面」)：使用者打開時，把這段對話的 Agent 正在用的
//! Chromium 畫面從容器傳到 WebUI。只看；沒有打開時容器內沒有程式在讀。
//!
//! 每段對話一個 `exec -i <容器> node /opt/uran/browser-view.cjs <session>`，逐行輸出畫面，這裡只留最新的一張。
//! WebUI 每次輪詢就往它的 stdin 寫一行 (空的，或使用者選的分頁)；10 秒沒有輪詢它自己結束。
//!
//! 畫面由容器提供 (不可信)：只收 JPEG，大小與寬高有上限，不存檔，也不寫進對話。

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Deserialize;
use uran_web_proto::chats::{BrowserRead, BrowserTab, BrowserView, is_tab_id};

use super::web::{OpResult, internal, to_value};
use super::{Context, agent, chat_images};
use crate::error::Result;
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
    /// 沒有時只有分頁變了，畫面不變
    #[serde(default)]
    data: Option<String>,
}

struct Viewer {
    session: String,
    started: Instant,
    /// 最近一次輪詢
    read: Instant,
    stdin: ChildStdin,
    latest: Arc<Mutex<BrowserView>>,
    ended: Arc<std::sync::atomic::AtomicBool>,
}

static VIEWERS: Mutex<BTreeMap<String, Viewer>> = Mutex::new(BTreeMap::new());
/// 使用者選的分頁 (對話 → session、分頁)：容器內的程式重新啟動時再送一次。只留最近的幾段
static PICKS: Mutex<BTreeMap<String, (String, String)>> = Mutex::new(BTreeMap::new());
const MAX_PICKS: usize = 64;
/// 畫面的編號：不分對話遞增，換了程式也不會重複。從 2 開始：`after` 為 1 表示還沒有畫面
static SEQ: AtomicU64 = AtomicU64::new(2);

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
        width,
        height,
        data: Some(crate::sanitize::base64(&bytes)),
    })
}

fn start(mut cmd: Command, session: &str) -> std::io::Result<Viewer> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdin = child.stdin.take().expect("piped");
    let mut out = BufReader::new(child.stdout.take().expect("piped"));
    let latest = Arc::new(Mutex::new(BrowserView::default()));
    let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (to, done) = (latest.clone(), ended.clone());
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
            if let Some(v) = parse(&line, &last) {
                *lock(&to) = v;
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        *lock(&to) = BrowserView {
            seq: SEQ.fetch_add(1, Ordering::Relaxed),
            ..BrowserView::default()
        };
        done.store(true, Ordering::Relaxed);
    });
    Ok(Viewer {
        session: session.to_string(),
        started: Instant::now(),
        read: Instant::now(),
        stdin,
        latest,
        ended,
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
        let v = start(command(ctx, &chat.environment, &session).map_err(internal)?, &session)
            .map_err(|e| internal(crate::error::Error::io("exec", e)))?;
        all.insert(id.to_string(), v);
    }
    let v = all.get_mut(id).ok_or("the browser view ended")?;
    v.read = Instant::now();
    let _ = v
        .stdin
        .write_all(format!("{pick}\n").as_bytes())
        .and_then(|()| v.stdin.flush());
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
        let mut v = start(cmd, "0123456789abcdef").unwrap();
        assert!(!lock(&v.latest).open);
        v.stdin.write_all(b"\n").unwrap();
        let wait = |what: &str, ok: &dyn Fn() -> bool| {
            let t = Instant::now();
            while !ok() {
                assert!(t.elapsed() < Duration::from_secs(10), "{what}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait("frame", &|| lock(&v.latest).open);
        let seq = lock(&v.latest).seq;
        v.stdin.write_all(b"\n").unwrap();
        wait("end", &|| v.ended.load(Ordering::Relaxed));
        // 結束後不留著舊畫面，編號仍往前
        assert!(!lock(&v.latest).open && lock(&v.latest).seq > seq);
    }

    /// 一行超過上限：不繼續累積，結束程式
    #[test]
    fn an_endless_line_ends_the_view() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "exec head -c 3000000 /dev/zero"]);
        let v = start(cmd, "0123456789abcdef").unwrap();
        let t = Instant::now();
        while !v.ended.load(Ordering::Relaxed) {
            assert!(t.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(lock(&v.latest).data.is_none());
    }
}

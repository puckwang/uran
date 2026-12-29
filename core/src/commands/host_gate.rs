//! 一般 (http) 轉送的 Host 檢查：看起來是 HTTP 的連線，Host 必須是這台電腦的位址，才把它接到容器內。
//!
//! cookie 不分 port：agent 的頁面可以讓瀏覽器改開 `http://uran.localhost:<轉送的 port>`，不檢查時容器內的服務
//! 會收到 WebUI 的 cookie；DNS rebinding 的網站也能以自己的名稱讀到 dev server。
//!
//! 要擋的是瀏覽器送出的請求 (格式固定、一次送完)；這台電腦上的其他程式本來就能直接連線，不在範圍內。
//! 只看連線的第一個請求：瀏覽器的連線不會換 Host 重用。其他協定 (資料庫、SSH、HTTP/2) 原樣通過。

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// request line 加 header 的上限 (Node 預設 16 KiB)。超過仍看不完時拒絕
const MAX_HEAD: usize = 64 * 1024;
/// client 還沒送資料時，容器內先送出的內容等這麼久才放行：不讓它搶在瀏覽器的請求之前回應；
/// 由伺服器先說話的協定 (SMTP、SSH) 只晚這一下
const GREETING: Duration = Duration::from_millis(300);
/// 只送了一個字就停住，不是瀏覽器：當成其他協定通過
const WORD_WAIT: Duration = Duration::from_secs(2);
/// 拒絕後等瀏覽器收完
const LINGER: Duration = Duration::from_millis(500);

const REFUSAL: &str = "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain; charset=utf-8\r\n\
Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n\
uran：這個轉送只能用 http://127.0.0.1:<port> 開。要用其他名稱時，改用 HTTPS 轉送。\n";

/// 收哪些 Host：`127.0.0.1`、`[::1]`，以及 `localhost`。WebUI 自己用 `localhost` 時不收它：頁面會收到 WebUI 的 cookie
#[derive(Clone, Copy)]
pub(super) struct Hosts {
    localhost: bool,
}

impl Hosts {
    pub(super) fn of(cfg: &crate::config::Config) -> Self {
        Self {
            localhost: !cfg.web.hostname.eq_ignore_ascii_case("localhost"),
        }
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Verdict {
    /// 還看不出來。`word`：目前只有一個字 (method 或其他協定的開頭)
    More {
        word: bool,
    },
    Pass,
    Refuse,
}

/// 依目前收到的開頭判斷
fn judge(buf: &[u8], hosts: Hosts) -> Verdict {
    use Verdict::{More, Pass, Refuse};
    let word = buf.iter().take_while(|b| is_token(**b)).count();
    match buf.get(word) {
        None if buf.len() < MAX_HEAD => return More { word: true },
        None => return Refuse,
        Some(b' ') if word > 0 => {}
        Some(_) => return Pass,
    }
    let mut lines = buf
        .split_inclusive(|b| *b == b'\n')
        .map(|l| l.strip_suffix(b"\n").map(|l| l.strip_suffix(b"\r").unwrap_or(l)));
    let more = if buf.len() < MAX_HEAD {
        More { word: false }
    } else {
        Refuse
    };
    let Some(Some(first)) = lines.next() else { return more };
    let version = first.trim_ascii_end().rsplit(|b| b.is_ascii_whitespace()).next();
    // HTTP/2 直接連線 (gRPC)：瀏覽器不會這樣連
    if first == b"PRI * HTTP/2.0" || !version.is_some_and(|v| v.len() > 5 && v[..5].eq_ignore_ascii_case(b"http/")) {
        return Pass;
    }
    let mut host = None;
    for line in lines {
        let Some(line) = line else { return more };
        if line.is_empty() {
            return if host.is_some_and(|h| is_local(h, hosts)) {
                Pass
            } else {
                Refuse
            };
        }
        // 續行、沒有冒號、名稱後有空白、夾帶 CR：各家伺服器解讀不同，一律拒絕
        let Some(at) = line.iter().position(|b| *b == b':') else {
            return Refuse;
        };
        let (name, value) = (&line[..at], line[at + 1..].trim_ascii());
        if name.is_empty() || !name.iter().all(|b| is_token(*b)) || line.contains(&b'\r') || line.contains(&0) {
            return Refuse;
        }
        if name.eq_ignore_ascii_case(b"host") && host.replace(value).is_some() {
            return Refuse;
        }
    }
    more
}

fn is_token(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// `127.0.0.1`、`localhost`、`[::1]`，可帶 port。`*.localhost` 不算：WebUI 的名稱也在其中
fn is_local(host: &[u8], hosts: Hosts) -> bool {
    let name = if host.starts_with(b"[") {
        5
    } else {
        host.iter().position(|b| *b == b':').unwrap_or(host.len())
    };
    let Some((name, port)) = host.split_at_checked(name) else {
        return false;
    };
    let port_ok = match port {
        [] => true,
        [b':', digits @ ..] => !digits.is_empty() && digits.len() <= 5 && digits.iter().all(u8::is_ascii_digit),
        _ => false,
    };
    port_ok
        && (name == b"127.0.0.1" || name == b"[::1]" || (hosts.localhost && name.eq_ignore_ascii_case(b"localhost")))
}

#[derive(PartialEq, Clone, Copy)]
enum State {
    /// client 還沒送資料
    Idle,
    /// 同上，但已等過 [`GREETING`]：伺服器先說話的協定
    Greeted,
    /// 正在看開頭
    Reading,
    Open,
    Refused,
}

/// 一個連線的檢查：[`Gate::admit`] 看 client 送來的，[`Gate::may_answer`] 擋住判斷完之前的回應
pub(super) struct Gate {
    hosts: Hosts,
    state: Mutex<State>,
    changed: Condvar,
}

impl Gate {
    pub(super) fn new(hosts: Hosts) -> Self {
        Self {
            hosts,
            state: Mutex::new(State::Idle),
            changed: Condvar::new(),
        }
    }

    fn set(&self, s: State) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = s;
        self.changed.notify_all();
    }

    /// 讀到能判斷為止。可以通過時回傳已讀的內容；拒絕時已回覆 client，回傳 `None`
    pub(super) fn admit(&self, client: &mut TcpStream) -> std::io::Result<Option<Vec<u8>>> {
        let r = self.read_head(client);
        let _ = client.set_read_timeout(None);
        match r {
            Ok(Some(head)) => {
                self.set(State::Open);
                Ok(Some(head))
            }
            other => {
                if matches!(other, Ok(None)) {
                    refuse(client);
                }
                self.set(State::Refused);
                other
            }
        }
    }

    fn read_head(&self, client: &mut TcpStream) -> std::io::Result<Option<Vec<u8>>> {
        let mut head = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            let n = match client.read(&mut buf) {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                // 只有一個字而停住 (見 [`WORD_WAIT`])
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                    return Ok(Some(head));
                }
                Err(e) => return Err(e),
            };
            if n == 0 {
                // 沒送完就結束：只有一個字 (或什麼都沒有) 不是 HTTP
                let whole = matches!(judge(&head, self.hosts), Verdict::More { word: true });
                return Ok(whole.then_some(head));
            }
            self.set(State::Reading);
            head.extend_from_slice(&buf[..n]);
            match judge(&head, self.hosts) {
                Verdict::Pass => return Ok(Some(head)),
                Verdict::Refuse => return Ok(None),
                Verdict::More { word } => client.set_read_timeout(word.then_some(WORD_WAIT))?,
            }
        }
    }

    /// 等到可以把容器內的回應送給 client；`false`：這個連線已拒絕
    pub(super) fn may_answer(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let (mut state, _) = self
            .changed
            .wait_timeout_while(state, GREETING, |s| *s == State::Idle)
            .unwrap_or_else(|e| e.into_inner());
        if *state == State::Idle {
            *state = State::Greeted;
        }
        let state = self
            .changed
            .wait_while(state, |s| *s == State::Reading)
            .unwrap_or_else(|e| e.into_inner());
        *state != State::Refused
    }
}

/// 回覆固定的內容 (不含收到的 Host)，再收掉還在路上的資料：直接關閉會讓瀏覽器收不到回覆
fn refuse(client: &mut TcpStream) {
    let _ = client.write_all(REFUSAL.as_bytes());
    let _ = client.shutdown(Shutdown::Write);
    let _ = client.set_read_timeout(Some(LINGER));
    let _ = std::io::copy(&mut client.take(1024 * 1024), &mut std::io::sink());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn judge(buf: &[u8]) -> Verdict {
        super::judge(buf, Hosts::of(&crate::config::Config::default()))
    }

    /// WebUI 用 `localhost` 時，轉送的 `localhost:<port>` 會收到它的 cookie：只收 IP
    #[test]
    fn the_name_of_the_webui_is_refused() {
        let mut cfg = crate::config::Config::default();
        cfg.web.hostname = "localhost".into();
        let hosts = Hosts::of(&cfg);
        for h in ["Host: localhost:3000", "Host: LOCALHOST", "Host: localhost"] {
            assert_eq!(super::judge(&get(h), hosts), Verdict::Refuse, "{h}");
        }
        for h in ["Host: 127.0.0.1:3000", "Host: [::1]:3000"] {
            assert_eq!(super::judge(&get(h), hosts), Verdict::Pass, "{h}");
        }
    }

    fn get(host: &str) -> Vec<u8> {
        format!("GET / HTTP/1.1\r\nAccept: */*\r\n{host}\r\n\r\n").into_bytes()
    }

    #[test]
    fn only_this_computer_is_a_host() {
        for h in [
            "Host: 127.0.0.1:3000",
            "Host: 127.0.0.1",
            "host:localhost:3000",
            "HOST: LocalHost",
            "Host: [::1]:3000",
            "Host: [::1]",
        ] {
            assert_eq!(judge(&get(h)), Verdict::Pass, "{h}");
        }
        for h in [
            "Host: uran.localhost:3000",
            "Host: URAN.LOCALHOST",
            "Host: localhost.",
            "Host: localhost.:3000",
            "Host: localhost.evil.com",
            "Host: evil-localhost",
            "Host: 127.0.0.1.evil.com",
            "Host: 127.0.0.1:3000@evil.com",
            "Host: evil.com:3000",
            "Host: 127.1",
            "Host: 2130706433",
            "Host: 0x7f.0.0.1",
            "Host: 0.0.0.0:3000",
            "Host: [::1].evil.com",
            "Host: [::1",
            "Host: [::ffff:127.0.0.1]",
            "Host: localhost:",
            "Host: localhost:3000a",
            "Host: localhost:300000",
            "Host: localhost, uran.localhost",
            "Host: localhost uran.localhost",
            "Host: \u{ff4c}ocalhost",
            "Host:",
            "X-Host: localhost",
            // 重複、續行、名稱後的空白、夾帶的 CR 與 NUL
            "Host: localhost\r\nHost: uran.localhost",
            "Host: uran.localhost\r\nHost: localhost",
            "Host: localhost\r\nhost: localhost",
            "Host: localhost\r\n .evil.com",
            "Host:\r\n localhost",
            "Host : uran.localhost\r\nHost: localhost",
            " Host: localhost",
            "Host: localhost\r\nX: a\rHost: uran.localhost",
            "Host: localhost\r\nX: a\0",
            "Host: localhost\r\nnonsense",
        ] {
            assert_eq!(judge(&get(h)), Verdict::Refuse, "{h:?}");
        }
        // 缺少 Host；只用 LF 換行、大小寫與多餘空白也看得出是 HTTP
        for bad in [
            "GET / HTTP/1.0\r\n\r\n",
            "GET / HTTP/1.1\nHost: uran.localhost\n\n",
            "get / http/1.1\r\nHost: uran.localhost\r\n\r\n",
            "GET  /a b  HTTP/1.1 \r\nHost: uran.localhost\r\n\r\n",
            "X-ANY-METHOD / HTTP/1.1\r\nHost: uran.localhost\r\n\r\n",
            "PRI / HTTP/2.0\r\nHost: uran.localhost\r\n\r\n",
            "GET http://localhost/ HTTP/1.1\r\nHost: uran.localhost\r\n\r\n",
        ] {
            assert_eq!(judge(bad.as_bytes()), Verdict::Refuse, "{bad:?}");
        }
        // Host 之後的內文不看
        let post = b"POST / HTTP/1.1\r\nHost: localhost\r\n\r\nHost: evil.com\r\n\r\n";
        assert_eq!(judge(post), Verdict::Pass);
    }

    /// 不論分成幾段，沒看完 header 之前不放行
    #[test]
    fn every_prefix_waits_for_the_whole_head() {
        for h in ["Host: uran.localhost", "Host: localhost"] {
            let all = get(h);
            for n in 0..all.len() {
                assert!(matches!(judge(&all[..n]), Verdict::More { .. }), "{h} {n}");
            }
        }
        let long = [b"GET /".as_slice(), &vec![b'a'; MAX_HEAD]].concat();
        assert_eq!(judge(&long), Verdict::Refuse);
        assert_eq!(judge(&vec![b'A'; MAX_HEAD]), Verdict::Refuse);
        let many = [b"GET / HTTP/1.1\r\n".as_slice(), &b"A: b\r\n".repeat(MAX_HEAD / 6)].concat();
        assert_eq!(judge(&many), Verdict::Refuse);
    }

    #[test]
    fn other_protocols_pass() {
        for data in [
            b"\x00\x00\x00\x08\x04\xd2\x16\x2f".as_slice(),
            b"\x16\x03\x01\x02\x00\x01",
            b"*1\r\n$4\r\nPING\r\n",
            b"PING\r\n",
            b"SSH-2.0-OpenSSH_9.9 Debian\r\n",
            b"EHLO localhost\r\n",
            b"get key\r\n",
            b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n",
            b"{\"jsonrpc\":\"2.0\"}\n",
        ] {
            assert_eq!(judge(data), Verdict::Pass, "{data:?}");
        }
    }
}

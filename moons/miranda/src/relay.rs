//! 與 core 的控制通道：一次只有一條連線；已有連線時，新的連線直接關閉 (避免其他程序搶走 core 的通道)。
//!
//! miranda → core：`{"id":N,"op":"…","agent":"…","session":"…","args":{…}}` (`session` 沒有時為空字串)
//! core → miranda：`{"id":N,"ok":true,"result":…}` 或 `{"id":N,"ok":false,"error":"…"}`
//!
//! 每行上限 [`MAX_LINE`]；超過、非 UTF-8 或格式錯誤的回覆一律丟棄並中斷連線 (fail closed)。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use crate::MAX_LINE;

type Reply = Result<Value, String>;

/// 等不到 core 的回覆：core 仍可能完成 (留言、push)；同樣的參數重送時 core 回傳上次的結果或說明，不會重複送出
pub const TIMED_OUT: &str = "uran core did not answer in time; the request may still complete: \
call the same tool again with the same arguments to get its result instead of changing them";

const NOT_CONNECTED: &str = "uran core is not connected";
const DISCONNECTED: &str = "uran core disconnected";

/// 控制通道的錯誤 (core 未連線、斷線、逾時)，不是 core 的回覆：查詢可以稍後再試
pub fn link_error(e: &str) -> bool {
    [NOT_CONNECTED, DISCONNECTED, TIMED_OUT].contains(&e)
}

#[derive(Default)]
struct Inner {
    /// (連線編號, 寫入端)
    tx: Option<(u64, mpsc::Sender<String>)>,
    pending: HashMap<u64, oneshot::Sender<Reply>>,
    generation: u64,
}

pub struct Relay {
    inner: Mutex<Inner>,
    next_id: AtomicU64,
    timeout: Duration,
}

/// 等待回覆的請求：回覆、逾時或呼叫端斷線 (future 被丟棄) 時都移除
struct Waiting<'a> {
    relay: &'a Relay,
    id: u64,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.relay.lock().pending.remove(&self.id);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CoreReply {
    id: u64,
    ok: bool,
    #[serde(default)]
    result: Value,
    #[serde(default)]
    error: Option<String>,
}

/// 讀一行 (不含換行)；EOF 為 `None`；超過 `limit` 或非 UTF-8 為錯誤。
pub async fn read_line<R: AsyncBufRead + Unpin>(reader: &mut R, limit: usize) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    let n = (&mut *reader)
        .take(limit as u64 + 1)
        .read_until(b'\n', &mut buf)
        .await?;
    if n == 0 {
        return Ok(None);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    } else if buf.len() > limit {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "line too long"));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid UTF-8"))
}

impl Relay {
    pub fn new(timeout: Duration) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner::default()),
            next_id: AtomicU64::new(1),
            timeout,
        })
    }

    /// 一般請求的等待上限
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub async fn connected(&self) -> bool {
        self.lock().tx.is_some()
    }

    /// 把請求交給 core 並等回覆 (逾時、未連線或連線中斷都是錯誤)。
    pub async fn call(&self, op: &str, agent: &str, session: &str, args: Value) -> Reply {
        self.call_with(op, agent, session, args, self.timeout).await
    }

    /// 同 [`Relay::call`]，指定等待上限 (`checkout` 需要 clone，比一般請求久)。
    pub async fn call_with(&self, op: &str, agent: &str, session: &str, args: Value, timeout: Duration) -> Reply {
        self.call_from(op, agent, session, args, timeout, None).await
    }

    /// 同 [`Relay::call_with`]，加上連線的來源 IP (`source`)：core 用來確認請求來自 agent 所屬 Environment 的
    /// 容器 (agent 網路的固定 IP；容器沒有 NET_ADMIN、NET_RAW，改不了自己的 IP)
    pub async fn call_from(
        &self,
        op: &str,
        agent: &str,
        session: &str,
        args: Value,
        timeout: Duration,
        source: Option<std::net::IpAddr>,
    ) -> Reply {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut line = json!({"id": id, "op": op, "agent": agent, "session": session, "args": args});
        if let Some(ip) = source {
            line["source"] = json!(ip.to_canonical().to_string());
        }
        let line = line.to_string();
        let (otx, orx) = oneshot::channel();
        let tx = {
            let mut g = self.lock();
            let Some((_, tx)) = &g.tx else {
                return Err(NOT_CONNECTED.into());
            };
            let tx = tx.clone();
            g.pending.insert(id, otx);
            tx
        };
        let _waiting = Waiting { relay: self, id };
        // core 不讀取時佇列會滿：送出也算在等待時間內
        let answer = async {
            if tx.send(line).await.is_err() {
                return Err(NOT_CONNECTED.into());
            }
            orx.await.unwrap_or_else(|_| Err(DISCONNECTED.into()))
        };
        tokio::time::timeout(timeout, answer)
            .await
            .unwrap_or_else(|_| Err(TIMED_OUT.into()))
    }

    /// 服務一條控制連線直到它結束。已有連線時回傳 `false` 並立即關閉新的連線。
    pub async fn attach<R, W>(self: &Arc<Self>, reader: R, mut writer: W) -> bool
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (tx, mut rx) = mpsc::channel::<String>(64);
        let generation = {
            let mut g = self.lock();
            if g.tx.is_some() {
                return false;
            }
            g.generation += 1;
            let gen_now = g.generation;
            g.tx = Some((gen_now, tx));
            gen_now
        };
        let write = tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                if writer.write_all(line.as_bytes()).await.is_err()
                    || writer.write_all(b"\n").await.is_err()
                    || writer.flush().await.is_err()
                {
                    break;
                }
            }
        });
        let mut reader = BufReader::new(reader);
        while let Ok(Some(line)) = read_line(&mut reader, MAX_LINE).await {
            let Ok(reply) = serde_json::from_str::<CoreReply>(&line) else {
                break;
            };
            let value = if reply.ok {
                Ok(reply.result)
            } else {
                Err(reply.error.unwrap_or_else(|| "request failed".into()))
            };
            let waiter = self.lock().pending.remove(&reply.id);
            if let Some(waiter) = waiter {
                let _ = waiter.send(value);
            }
        }
        write.abort();
        let mut g = self.lock();
        if g.tx.as_ref().is_some_and(|(n, _)| *n == generation) {
            g.tx = None;
            // 等待中的請求立即失敗，不必等到逾時
            g.pending.clear();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn lines(input: &[u8], limit: usize) -> Vec<std::io::Result<Option<String>>> {
        let mut r = BufReader::new(input);
        let mut out = Vec::new();
        loop {
            let x = read_line(&mut r, limit).await;
            let stop = !matches!(x, Ok(Some(_)));
            out.push(x);
            if stop {
                return out;
            }
        }
    }

    #[tokio::test]
    async fn line_limit_is_exact() {
        async fn read(input: &[u8], limit: usize) -> std::io::Result<Option<String>> {
            read_line(&mut tokio::io::BufReader::new(input), limit).await
        }
        assert_eq!(read(b"", 4).await.unwrap(), None);
        assert_eq!(read(b"\n", 4).await.unwrap().as_deref(), Some(""));
        assert_eq!(
            read(b"abcd\n", 4).await.unwrap().as_deref(),
            Some("abcd"),
            "exactly the limit + newline"
        );
        assert_eq!(
            read(b"abcd", 4).await.unwrap().as_deref(),
            Some("abcd"),
            "exactly the limit at EOF"
        );
        assert!(read(b"abcde\n", 4).await.is_err(), "limit + 1");
        assert!(read(b"abcde", 4).await.is_err());
        // 多位元組字元以 bytes 計
        assert_eq!(read("界a\n".as_bytes(), 4).await.unwrap().as_deref(), Some("界a"));
        assert!(read("界ab\n".as_bytes(), 4).await.is_err(), "5 bytes");
        assert!(read(&[0xff, b'\n'], 4).await.is_err(), "invalid UTF-8");
        // 實際上限 1 MiB
        let at = [vec![b'a'; MAX_LINE], vec![b'\n']].concat();
        assert_eq!(read(&at, MAX_LINE).await.unwrap().unwrap().len(), 1_048_576);
        let over = [vec![b'a'; MAX_LINE + 1], vec![b'\n']].concat();
        assert!(read(&over, MAX_LINE).await.is_err());
    }

    #[tokio::test]
    async fn line_limits_and_utf8() {
        let ok = lines(b"a\nbc\n", 4).await;
        assert_eq!(ok[0].as_ref().unwrap().as_deref(), Some("a"));
        assert_eq!(ok[1].as_ref().unwrap().as_deref(), Some("bc"));
        assert!(matches!(ok[2], Ok(None)));
        assert!(lines(b"12345\n", 4).await[0].is_err(), "too long");
        assert!(lines(b"1234\n", 4).await[0].is_ok(), "exactly the limit");
        assert!(lines(b"\xff\xfe\n", 4).await[0].is_err(), "invalid UTF-8");
        assert_eq!(lines(b"tail", 8).await[0].as_ref().unwrap().as_deref(), Some("tail"));
    }

    #[tokio::test]
    async fn not_connected_fails_fast() {
        let relay = Relay::new(Duration::from_secs(5));
        assert!(!relay.connected().await);
        assert_eq!(
            relay.call("list_tasks", "main", "", json!({})).await.unwrap_err(),
            "uran core is not connected"
        );
    }

    /// 假的 core：讀請求、以 `answer` 產生回覆。
    async fn fake_core(relay: &Arc<Relay>, answer: fn(Value) -> Option<String>) {
        let (ours, theirs) = tokio::io::duplex(MAX_LINE * 2);
        let (r, w) = tokio::io::split(theirs);
        let relay2 = relay.clone();
        tokio::spawn(async move { relay2.attach(r, w).await });
        tokio::spawn(async move {
            let (cr, mut cw) = tokio::io::split(ours);
            let mut cr = BufReader::new(cr);
            while let Ok(Some(line)) = read_line(&mut cr, MAX_LINE).await {
                let req: Value = serde_json::from_str(&line).unwrap();
                if let Some(reply) = answer(req) {
                    cw.write_all(reply.as_bytes()).await.unwrap();
                    cw.write_all(b"\n").await.unwrap();
                }
            }
        });
        for _ in 0..100 {
            if relay.connected().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("fake core did not attach");
    }

    #[tokio::test]
    async fn round_trip_error_and_timeout() {
        let relay = Relay::new(Duration::from_millis(200));
        fake_core(&relay, |req| match req["op"].as_str() {
            Some("list_tasks") => Some(json!({"id": req["id"], "ok": true, "result": [{"id": 1}]}).to_string()),
            Some("claim_task") => Some(json!({"id": req["id"], "ok": false, "error": "not queued"}).to_string()),
            _ => None,
        })
        .await;
        assert_eq!(
            relay.call("list_tasks", "main", "", json!({})).await.unwrap(),
            json!([{"id": 1}])
        );
        assert_eq!(
            relay
                .call("claim_task", "main", "", json!({"id": 1}))
                .await
                .unwrap_err(),
            "not queued"
        );
        assert_eq!(
            relay.call("complete_task", "main", "", json!({})).await.unwrap_err(),
            TIMED_OUT
        );
        assert!(TIMED_OUT.starts_with("uran core did not answer in time"));
    }

    /// core 停止讀取 (連線未斷)：佇列滿了之後的請求一樣逾時；逾時與中途放棄的都不留在等待清單
    #[tokio::test]
    async fn a_stuck_core_times_out_every_request() {
        let relay = Relay::new(Duration::from_millis(200));
        let (_ours, theirs) = tokio::io::duplex(64);
        let (r, w) = tokio::io::split(theirs);
        let relay2 = relay.clone();
        tokio::spawn(async move { relay2.attach(r, w).await });
        while !relay.connected().await {
            tokio::task::yield_now().await;
        }
        let calls: Vec<_> = (0..80)
            .map(|_| {
                let relay = relay.clone();
                tokio::spawn(async move {
                    relay
                        .call("list_tasks", "main", "", json!({"x": "y".repeat(100)}))
                        .await
                })
            })
            .collect();
        for c in calls {
            let r = tokio::time::timeout(Duration::from_secs(5), c).await.expect("hangs");
            assert_eq!(r.unwrap().unwrap_err(), TIMED_OUT);
        }
        assert!(relay.lock().pending.is_empty());
        let dropped = relay.call_with("list_tasks", "main", "", json!({}), Duration::from_secs(60));
        assert!(tokio::time::timeout(Duration::from_millis(50), dropped).await.is_err());
        assert!(relay.lock().pending.is_empty(), "an abandoned request is still tracked");
    }

    #[tokio::test]
    async fn second_control_connection_is_refused() {
        let relay = Relay::new(Duration::from_secs(2));
        fake_core(&relay, |req| {
            Some(json!({"id": req["id"], "ok": true, "result": "first"}).to_string())
        })
        .await;
        // 其他程序 (第二個 daemon、手動 exec) 接上：立即被關閉，原本的通道不受影響
        let (_ours, theirs) = tokio::io::duplex(1024);
        let (r, w) = tokio::io::split(theirs);
        assert!(!relay.attach(r, w).await);
        assert_eq!(
            relay.call("list_tasks", "main", "", json!({})).await.unwrap(),
            json!("first")
        );
    }

    #[tokio::test]
    async fn malformed_reply_drops_the_connection() {
        let relay = Relay::new(Duration::from_secs(2));
        fake_core(&relay, |req| {
            Some(format!("{{\"id\":{},\"ok\":true,\"extra\":1}}", req["id"]))
        })
        .await;
        let err = relay.call("list_tasks", "main", "", json!({})).await.unwrap_err();
        assert_eq!(err, "uran core disconnected");
        assert!(!relay.connected().await);
    }
}

//! 同一個編號的寫入只執行一次，重送時回第一次的結果 (`host_requests` 表)。用在兩處：其他主機送來的請求
//! ([`super::hosts`]，斷線後自動重送)，與 WebUI 送出的訊息 ([`by_user`]，使用者按「重試」)。

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use uran_web_proto::chats::ChatId;

use super::web::{self, OpResult};
use super::{Context, chat};
use crate::error::Error;
use crate::tasks::{Store, host_requests::Begin};

/// 重送時第一次的還在執行：等它的結果多久
const WAIT_RUNNING: Duration = Duration::from_secs(75);

/// 正在執行的編號
#[derive(Default)]
pub struct Once(Mutex<HashSet<String>>);

/// 結束 (含 panic) 時移除
struct Running<'a>(&'a Once, &'a str);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.lock().remove(self.1);
    }
}

impl Once {
    fn lock(&self) -> MutexGuard<'_, HashSet<String>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `hash`：內容，同一個編號換了內容時拒絕。`again`：這個錯誤是「什麼都沒做」，重送時再執行一次
    pub fn run(
        &self,
        ctx: &Context,
        request: &str,
        hash: &str,
        again: impl Fn(&str) -> bool,
        run: impl FnOnce() -> OpResult,
    ) -> OpResult {
        let store = Store::open(&ctx.home).map_err(web::internal)?;
        let begin = {
            // 登記與加入 running 之間，重送的同一個請求不會看到「沒有在執行」
            let mut running = self.lock();
            let b = store.host_request_begin(request, hash).map_err(web::internal)?;
            if b == Begin::New {
                running.insert(request.to_string());
            }
            b
        };
        let mut done = match begin {
            Begin::Conflict => return Err("request: this request ID was used for something else".into()),
            Begin::New => {
                let _running = Running(self, request);
                let result = run();
                if result.as_ref().is_err_and(|e| again(e)) {
                    store.host_request_forget(request).map_err(web::internal)?;
                    return result;
                }
                let reply = serde_json::to_string(&result).map_err(|e| web::internal(Error::new(e.to_string())))?;
                if let Err(e) = store.host_request_finish(request, &reply) {
                    // 已經執行了：照實回覆，只是重送時會說結果不明
                    let _ = web::internal(e);
                }
                return result;
            }
            Begin::Seen(done) => done,
        };
        let deadline = Instant::now() + WAIT_RUNNING;
        loop {
            if let Some(reply) = done {
                return serde_json::from_str::<OpResult>(&reply)
                    .map_err(|e| web::internal(Error::new(e.to_string())))?;
            }
            // 先看有沒有在執行再讀結果：執行完先寫結果才移除，不會兩個都沒看到
            let running = self.lock().contains(request);
            done = store.host_request_reply(request).map_err(web::internal)?;
            if done.is_none() && !running {
                return Err(
                    "uran restarted there during this operation, so its result is unknown; check before trying again"
                        .into(),
                );
            }
            if done.is_none() {
                if Instant::now() >= deadline {
                    return Err("this operation is still running there; check its result before trying again".into());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

static BY_USER: std::sync::LazyLock<Once> = std::sync::LazyLock::new(Once::default);

/// WebUI 送出的訊息。沒有編號時照常執行 (不能重試)。沒送出的失敗不記，重試時再送一次；
/// 回合已開始才失敗的算送出了 ([`chat::started`])
pub(super) fn by_user(
    ctx: &Context,
    request: Option<&ChatId>,
    op: &str,
    args: &impl Serialize,
    run: impl FnOnce() -> OpResult,
) -> OpResult {
    let Some(id) = request else { return run() };
    let args = serde_json::to_string(args).map_err(|e| web::internal(Error::new(e.to_string())))?;
    let hash = crate::assets::sha256_hex(format!("{op}\n{args}").as_bytes());
    // 其他主機的編號只有英數字：不會相同
    BY_USER.run(ctx, &format!("web:{}", id.as_str()), &hash, |e| !chat::started(e), run)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use serde_json::json;

    use super::*;

    /// 重試：送到的回第一次的結果、不再執行；沒送到的再執行；換了內容拒絕；中斷過的說明結果不明
    #[test]
    fn a_message_is_sent_once() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let ctx = Context::for_test(home, Default::default());
        let id = |n: u8| ChatId::parse(&format!("0f8fad5b-d9cb-469f-a165-7086772895{n:02}")).unwrap();
        let n = Cell::new(0);
        let send = |r: &ChatId, text: &str, result: OpResult| {
            by_user(&ctx, Some(r), "chats.send", &json!({"text": text}), || {
                n.set(n.get() + 1);
                result
            })
        };
        let refused = || Err("chat x is closed".to_string());
        assert_eq!(send(&id(1), "a", refused()), refused());
        assert_eq!(send(&id(1), "a", Ok(json!({"queued": 3}))), Ok(json!({"queued": 3})));
        assert_eq!(n.get(), 2);
        assert_eq!(send(&id(1), "a", refused()), Ok(json!({"queued": 3})));
        assert!(send(&id(1), "b", refused()).unwrap_err().contains("something else"));
        assert_eq!(n.get(), 2);
        // 回合開始後才失敗：訊息已在對話中
        let failed = || Err("could not start the agent: x".to_string());
        assert_eq!(send(&id(2), "a", failed()), failed());
        assert_eq!(send(&id(2), "a", Ok(json!({}))), failed());
        assert_eq!(n.get(), 3);
        // 沒有編號：每次都執行
        for _ in 0..2 {
            by_user(&ctx, None, "chats.send", &json!({}), || {
                n.set(n.get() + 1);
                Ok(json!({}))
            })
            .unwrap();
        }
        assert_eq!(n.get(), 5);
        // 執行中 daemon 結束
        let args = serde_json::to_string(&json!({"text": "a"})).unwrap();
        let hash = crate::assets::sha256_hex(format!("chats.send\n{args}").as_bytes());
        let key = format!("web:{}", id(3).as_str());
        Store::open(&ctx.home).unwrap().host_request_begin(&key, &hash).unwrap();
        assert!(send(&id(3), "a", Ok(json!({}))).unwrap_err().contains("unknown"));
        assert_eq!(n.get(), 5);
    }

    /// 還在送時又重試：等第一次的結果，不送兩次
    #[test]
    fn a_retry_waits_for_the_first_one() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let ctx = Context::for_test(home, Default::default());
        let id = ChatId::parse("0f8fad5b-d9cb-469f-a165-708677289599").unwrap();
        let (started, wait) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let (ctx, id) = (&ctx, &id);
            s.spawn(move || {
                by_user(ctx, Some(id), "chats.send", &json!({}), || {
                    started.send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(300));
                    Ok(json!({"queued": 1}))
                })
            });
            wait.recv().unwrap();
            let again = by_user(ctx, Some(id), "chats.send", &json!({}), || unreachable!());
            assert_eq!(again, Ok(json!({"queued": 1})));
        });
    }
}

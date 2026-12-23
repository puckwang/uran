//! Environment 的容器暫時不能用時 (等 session 結束後重建、起不來)，排入的回合留著、過一會自動再開始，
//! 不必由使用者重送 (`docs/web/chats.md`「容器暫時不能用」)。只在 daemon 的記憶體：重啟後重新計算，排入的本身在資料庫

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::services::{Unavailable, unavailable};
use crate::tasks::Store;

/// 再試的間隔：起不來時每次加倍
const RETRY: Duration = Duration::from_secs(30);
/// 起不來連續幾次後放棄 (約 15 分鐘)；等 session 結束的不限次數
const TRIES: u32 = 6;
/// 放棄之後再試的間隔 ([`rest`])
const REST: Duration = Duration::from_secs(900);
/// 最後一次之後這麼久沒有再失敗：重新計算 (對話被取消等，沒有人清除紀錄)
const FORGET: Duration = Duration::from_secs(1800);

/// 通知的種類 (WebUI 的 `lib/coreText.ts` 依它翻譯)
pub const NOTICE: &str = "held";

struct Held {
    tries: u32,
    next: Instant,
}

static HELD: Mutex<BTreeMap<String, Held>> = Mutex::new(BTreeMap::new());

fn held_map() -> MutexGuard<'static, BTreeMap<String, Held>> {
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

/// 還沒到再試的時間 (`key`：對話 id，或 `schedule:<id>`)
pub fn waiting(key: &str) -> bool {
    held_map().get(key).is_some_and(|h| h.next > Instant::now())
}

/// 開始不了的原因 `err` 是暫時的：留著，之後再試，第一次時通知使用者。`false`：不是暫時的，或試了太多次，照原本的失敗處理
pub fn keep(store: &Store, key: &str, agent: &str, err: &str) -> bool {
    let Some(first) = keep_at(key, err, Instant::now()) else {
        return false;
    };
    dlog!("{key}: waiting: {}", crate::sanitize::terminal_safe(err));
    if first {
        let _ = store.notice_add(
            agent,
            NOTICE,
            &format!("{agent}: a turn is waiting and starts by itself: {err}"),
            None,
        );
    }
    true
}

/// [`keep`] 的判斷：留著時為 `Some(是不是第一次)`
fn keep_at(key: &str, err: &str, now: Instant) -> Option<bool> {
    let mut all = held_map();
    all.retain(|_, h| now.saturating_duration_since(h.next) < FORGET);
    let Some(why) = unavailable(err) else {
        all.remove(key);
        return None;
    };
    let first = !all.contains_key(key);
    let h = all.entry(key.to_string()).or_insert(Held { tries: 0, next: now });
    let wait = match why {
        Unavailable::InUse => RETRY,
        Unavailable::NotReady => {
            h.tries += 1;
            if h.tries >= TRIES {
                all.remove(key);
                return None;
            }
            RETRY * (1 << (h.tries - 1))
        }
    };
    h.next = now + wait;
    Some(first)
}

/// 正在等 (第一次留著之後、開始或放棄之前)
pub fn held(key: &str) -> bool {
    held_map().contains_key(key)
}

/// 放棄了，但工作還留在別處、之後會再試 (Thread 的通知)：隔 [`REST`] 才再試一次，仍失敗也不再通知使用者
pub fn rest(key: &str) {
    held_map().insert(
        key.to_string(),
        Held {
            tries: TRIES - 1,
            next: Instant::now() + REST,
        },
    );
}

/// 開始了：清除紀錄
pub fn done(key: &str) {
    held_map().remove(key);
}

/// 當作已到再試的時間
#[cfg(test)]
pub fn expire_for_test(key: &str) {
    if let Some(h) = held_map().get_mut(key) {
        h.next = Instant::now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IN_USE: &str = "the environment is waiting to be rebuilt: x";
    const NOT_READY: &str = "the environment is not ready: x";

    /// 起不來：30 秒起每次加倍，第 6 次放棄；其他原因不留
    #[test]
    fn a_container_that_does_not_start_is_retried_a_few_times() {
        let mut now = Instant::now();
        let mut waits = Vec::new();
        for i in 0..5 {
            assert_eq!(keep_at("hold-a", NOT_READY, now), Some(i == 0));
            let next = held_map()["hold-a"].next;
            waits.push((next - now).as_secs());
            now = next;
        }
        assert_eq!(waits, [30, 60, 120, 240, 480]);
        assert_eq!(keep_at("hold-a", NOT_READY, now), None, "gives up");
        assert!(!waiting("hold-a"));
        assert_eq!(keep_at("hold-a", "no agent x", now), None);
        // 原因只在別處提到這段文字 (例如 Agent 寫的內容) 時不算
        assert_eq!(keep_at("hold-a", &format!("x {NOT_READY}"), now), None);
    }

    /// 放棄後仍留著的工作：隔一段時間再試，失敗時不再通知
    #[test]
    fn a_rested_chat_fails_again_without_a_new_notice() {
        rest("hold-c");
        assert!(waiting("hold-c") && held("hold-c"));
        let at = held_map()["hold-c"].next;
        assert_eq!(keep_at("hold-c", NOT_READY, at), None);
        rest("hold-c");
        // 改為等 session 結束：留著，但不算第一次
        assert_eq!(keep_at("hold-c", IN_USE, at), Some(false));
        done("hold-c");
    }

    /// 等 session 結束：不限次數，每 30 秒看一次；開始後清除
    #[test]
    fn waiting_for_sessions_has_no_limit() {
        let mut now = Instant::now();
        for i in 0..50 {
            assert_eq!(keep_at("hold-b", IN_USE, now), Some(i == 0));
            assert_eq!((held_map()["hold-b"].next - now).as_secs(), 30);
            now += RETRY;
        }
        assert!(waiting("hold-b"));
        done("hold-b");
        assert!(!waiting("hold-b"));
    }
}

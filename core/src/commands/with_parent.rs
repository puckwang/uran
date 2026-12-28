//! 交給主對話決定的請求 (`docs/web/threads.md`「先不打斷你」)：主對話處理中先不列給使用者、不計數、不通知；
//! 主對話不能決定、看過沒有決定，或 [`HOLD_MS`] 內沒有決定時才列出。
//!
//! 只影響 WebUI 顯示什麼：請求照樣等待中，使用者開啟那個 Thread 仍可直接決定。在 daemon 的記憶體：
//! 重啟後、記錄不到、判斷不出來時一律列給使用者。

use std::sync::Mutex;

use super::threads::{self, Asked};
use super::{chat, quota_resume};
use crate::config::Config;
use crate::tasks::Store;
use crate::tasks::chats::Chat;

/// 主對話最多有多久可以先決定。權限詢問 10 分鐘後自動拒絕 (`chat::PERMIT_MS`)：剩下的時間留給使用者
pub(super) const HOLD_MS: i64 = 2 * 60_000;

struct Held {
    asked: Asked,
    /// 要決定的對話 (上一層)
    parent: String,
    until_ms: i64,
    /// 已列給使用者：之後不再收回 (留著紀錄到有人決定為止)
    listed: bool,
}

static HELD: Mutex<Vec<Held>> = Mutex::new(Vec::new());

/// 不持有這個鎖時才能呼叫 `chat` (回合的鎖) 與讀資料庫：`chat` 持有回合的鎖時會呼叫 [`holds_prompt`]
fn held() -> std::sync::MutexGuard<'static, Vec<Held>> {
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

/// 已請 `parent` 決定 `asked`：先不列給使用者。曾經列過的、`parent` 現在決定不了的照常列出
pub(super) fn hold(store: &Store, cfg: &Config, parent: &Chat, asked: Asked, now: i64) {
    if !threads::may_decide_now(store, cfg, parent) || !reachable(store, cfg, parent, now) {
        return;
    }
    let mut list = held();
    if !list.iter().any(|x| x.asked == asked) {
        list.push(Held {
            asked,
            parent: parent.id.clone(),
            until_ms: now + HOLD_MS,
            listed: false,
        });
    }
}

/// 主對話在回合中，或還可以喚醒。其他主機的主對話看不到狀態：只看期限
fn reachable(store: &Store, cfg: &Config, parent: &Chat, now: i64) -> bool {
    parent.origin == "host"
        || chat::running(&parent.id)
        || (threads::wakes_left(store, cfg, parent, now) && !quota_resume::holds(store, &parent.id))
}

fn holds(asked: &Asked) -> bool {
    let now = crate::time::now_ms();
    held()
        .iter()
        .any(|x| !x.listed && now < x.until_ms && x.asked == *asked)
}

/// 主對話正在決定這個核准
pub(super) fn holds_approval(id: i64) -> bool {
    holds(&Asked::Approval(id))
}

/// 主對話正在決定這個權限詢問
pub(super) fn holds_prompt(request_id: &str) -> bool {
    holds(&Asked::Prompt(request_id.to_string()))
}

/// `asked` 之前就有了：沒有先不列出的紀錄時，當作已列給使用者
pub(super) fn keep_listed(asked: Asked) {
    let mut list = held();
    if !list.iter().any(|x| x.asked == asked) {
        list.push(Held {
            asked,
            parent: String::new(),
            until_ms: 0,
            listed: true,
        });
    }
}

/// 主對話不決定了：列給使用者
pub(super) fn list(asked: &Asked) {
    for x in held().iter_mut().filter(|x| x.asked == *asked) {
        x.listed = true;
    }
}

/// 每秒：已決定的移除；到期的、主對話決定不了或看過沒有決定的列給使用者
pub(super) fn review(store: &Store, cfg: &Config, now: i64) {
    let all: Vec<(Asked, String, bool)> = held()
        .iter()
        .map(|x| (x.asked.clone(), x.parent.clone(), x.listed || now >= x.until_ms))
        .collect();
    for (asked, parent, listed) in all {
        if !threads::still_waiting(store, &asked) {
            held().retain(|x| x.asked != asked);
        } else if listed || !deciding(store, cfg, &parent, &asked, now) {
            list(&asked);
        }
    }
}

/// 主對話還會決定 `asked`：在回合中、還沒送達、之後會再問一次，或已核准正要生效
fn deciding(store: &Store, cfg: &Config, parent: &str, asked: &Asked, now: i64) -> bool {
    let Ok(Some(p)) = store.chat(parent) else {
        return false;
    };
    match threads::scheduled_delay(asked) {
        Some(0) => return true,
        // 設了等待：倒數期間要看得到，才能取消
        Some(_) => return false,
        None => {}
    }
    if !threads::may_decide_now(store, cfg, &p) || !threads::decidable(store, cfg, asked) {
        return false;
    }
    p.origin == "host"
        || chat::running(&p.id)
        || (threads::to_be_asked(store, parent, asked) && reachable(store, cfg, &p, now))
}

/// 每個測試的 tasks.db 都從 1 編號 ([`threads::forget_approvals`])
#[cfg(test)]
pub(super) fn forget() {
    held().clear();
}

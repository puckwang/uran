//! 整份讀進記憶體的 metadata 的名額：由送出上游請求、讀取、改寫到送完給客戶端為止。
//!
//! 除了全部的上限，另外限制每個來源 IP、每個上游，以及同一來源對同一上游：一個慢的上游或一個不讀回應的 Environment
//! 都用不完名額，其他的照常安裝。等不到名額的 (正常安裝只等前面的讀完) 回 503，由客戶端重試。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// 全部；最壞情況約 48 × 64 MB (改寫期間另有一份)
const TOTAL: usize = 48;
const PER_UPSTREAM: usize = 40;
const PER_CLIENT: usize = 32;
/// 同一來源對同一上游
const PER_PAIR: usize = 24;
// 任一來源、上游用完自己的份後，其他的都還有名額
const _: () = assert!(PER_PAIR < PER_CLIENT && PER_CLIENT < PER_UPSTREAM && PER_UPSTREAM < TOTAL);
/// 等名額的上限 (同 npm 預設的 fetch-timeout)
const WAIT: Duration = Duration::from_secs(300);
/// 超過這個數量時清掉沒有人用的來源、上游
const PRUNE: usize = 256;

pub struct Slots {
    total: Arc<Semaphore>,
    shares: Mutex<HashMap<(String, String), Arc<Semaphore>>>,
    wait: Duration,
}

/// 佔用中的名額，drop 時歸還
pub struct Slot {
    _permits: [OwnedSemaphorePermit; 4],
}

impl Default for Slots {
    fn default() -> Self {
        Self {
            total: Arc::new(Semaphore::new(TOTAL)),
            shares: Mutex::default(),
            wait: WAIT,
        }
    }
}

impl Slots {
    fn share(&self, client: &str, upstream: &str, limit: usize) -> Arc<Semaphore> {
        let mut shares = self.shares.lock().unwrap_or_else(PoisonError::into_inner);
        if shares.len() >= PRUNE {
            shares.retain(|_, s| Arc::strong_count(s) > 1);
        }
        shares
            .entry((client.to_string(), upstream.to_string()))
            .or_insert_with(|| Arc::new(Semaphore::new(limit)))
            .clone()
    }

    /// 等到名額；超過期限為 `None`。由小的份開始拿：在自己的份內排隊的不佔用共用的名額
    pub async fn acquire(&self, client: &str, upstream: &str) -> Option<Slot> {
        // 空字串代表不分來源或不分上游的那一份
        let pair = self.share(client, upstream, PER_PAIR);
        let mine = self.share(client, "", PER_CLIENT);
        let theirs = self.share("", upstream, PER_UPSTREAM);
        tokio::time::timeout(self.wait, async {
            Some(Slot {
                _permits: [
                    pair.acquire_owned().await.ok()?,
                    mine.acquire_owned().await.ok()?,
                    theirs.acquire_owned().await.ok()?,
                    self.total.clone().acquire_owned().await.ok()?,
                ],
            })
        })
        .await
        .ok()
        .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slots() -> Slots {
        Slots {
            wait: Duration::from_millis(50),
            ..Slots::default()
        }
    }

    async fn fill(s: &Slots, client: &str, upstream: &str) -> Vec<Slot> {
        let mut held = Vec::new();
        while let Some(x) = s.acquire(client, upstream).await {
            held.push(x);
        }
        held
    }

    /// 一個來源、一個上游都用不完名額；等不到時逾時，歸還後可再用
    #[tokio::test]
    async fn one_client_or_upstream_cannot_take_everything() {
        let s = slots();
        let a = fill(&s, "10.0.0.1", "slow.example").await;
        assert_eq!(a.len(), 24);
        // 同一來源的其他上游、其他來源的同一上游都還可以
        let b = fill(&s, "10.0.0.1", "registry.npmjs.org").await;
        assert_eq!(b.len(), 8);
        let c = fill(&s, "10.0.0.2", "slow.example").await;
        assert_eq!(c.len(), 16);
        // 全部用完：新的來源也要等，歸還一個就可以
        assert!(s.acquire("10.0.0.3", "api.nuget.org").await.is_none());
        drop(b);
        assert!(s.acquire("10.0.0.3", "api.nuget.org").await.is_some());
        drop((a, c));
        assert_eq!(s.total.available_permits(), TOTAL);
    }

    #[tokio::test]
    async fn unused_shares_are_pruned() {
        let s = slots();
        let kept = s.acquire("kept", "u").await.unwrap();
        for i in 0..PRUNE * 2 {
            drop(s.acquire(&format!("c{i}"), "u").await.unwrap());
        }
        let shares = s.shares.lock().unwrap();
        assert!(shares.len() <= PRUNE + 3, "{}", shares.len());
        assert_eq!(
            shares[&("kept".to_string(), "u".to_string())].available_permits(),
            PER_PAIR - 1
        );
        drop(kept);
    }
}

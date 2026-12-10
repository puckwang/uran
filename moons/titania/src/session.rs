//! 登入 session 與失敗退避 (docs/web/README.md「登入與 session」)。只在記憶體：titania 重啟後全部失效。
//!
//! - session id 與 CSRF token 各 256 bit 隨機；表中以 SHA-256(session id) 為 key (查表時間不洩漏 id 本身)
//! - API 一律要 cookie 與 `X-Uran-CSRF` 兩者 ([`Sessions::authorize`])：cookie 不分 port，會被送到
//!   localhost 的其他伺服器，所以 cookie 單獨外洩時必須無法使用；token 只在登入的回應出現一次
//! - cookie `__Host-uran-<啟動時的隨機 hex>`：`Secure; HttpOnly; SameSite=Strict; Path=/`，不設 `Max-Age`
//! - 閒置或登入超過上限時失效 (init 的 `idle_minutes`、`max_hours`，預設 30 分鐘、12 小時)；帳密 (init) 改變時全部失效
//! - 閒置以使用者操作計算：前端背景輪詢 (`X-Uran-Poll: 1`) 通過驗證也不延長閒置時間
//! - 以 wall clock (`SystemTime`) 計時，主機睡眠的時間也算；時鐘倒退時視為失效

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};

use axum::http::HeaderMap;
use sha2::{Digest, Sha256};
use uran_web_proto::Username;
use uran_web_proto::admin::LogoutReason;

use crate::checks::ct_eq;
use crate::random;

/// 預設的閒置上限與登入後的有效時間
pub const IDLE: Duration = Duration::from_secs(30 * 60);
pub const MAX_AGE: Duration = Duration::from_secs(12 * 60 * 60);

/// session 的時間上限 (init 帶來)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub idle: Duration,
    pub max_age: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            idle: IDLE,
            max_age: MAX_AGE,
        }
    }
}
/// 同時存在的 session 上限 (超過時淘汰最舊的)
pub const MAX_SESSIONS: usize = 32;

pub struct Session {
    pub user: Username,
    pub csrf: String,
    /// 建立時的帳密版本 (init 換了帳號或密碼就失效)
    pub credentials: u64,
    created: SystemTime,
    last: SystemTime,
}

/// API 被拒絕的原因
#[derive(Debug, PartialEq, Eq)]
pub enum Denied {
    /// 沒有有效的 session (401)
    Login,
    /// token 缺少或不符 (403；不分原因)
    Token,
}

pub struct Sessions {
    cookie_name: String,
    map: HashMap<[u8; 32], Session>,
    /// 新登入、重新登入、登出其他 session 時順便清掉的 session 的結束原因 (呼叫端以 [`Sessions::take_ended`]
    /// 取出並寫登出稽核)。帳密改變而失效的不算
    ended: Vec<LogoutReason>,
    limits: Limits,
}

fn key(id: &str) -> [u8; 32] {
    Sha256::digest(id.as_bytes()).into()
}

impl Default for Sessions {
    fn default() -> Self {
        Self::new()
    }
}

impl Sessions {
    pub fn new() -> Self {
        Self {
            cookie_name: format!("__Host-uran-{}", random::hex(&random::bytes::<8>())),
            map: HashMap::new(),
            ended: Vec::new(),
            limits: Limits::default(),
        }
    }

    /// 之後的判斷改用新的上限 (init 換了設定；已存在的 session 也立即套用)
    pub fn set_limits(&mut self, limits: Limits) {
        self.limits = limits;
    }

    pub fn cookie_name(&self) -> &str {
        &self.cookie_name
    }

    /// 新 session：回傳 (session id, CSRF token)。順便清掉已結束的 (idle、expired) 與超過上限時最舊的 (evicted)，
    /// 原因記在 [`Sessions::take_ended`]
    pub fn create(&mut self, user: Username, credentials: u64, now: SystemTime) -> (String, String) {
        self.drop_dead(credentials, now);
        while self.map.len() >= MAX_SESSIONS {
            let oldest = self.map.iter().min_by_key(|(_, s)| s.created).map(|(k, _)| *k);
            let Some(s) = oldest.and_then(|k| self.map.remove(&k)) else {
                break;
            };
            if s.credentials == credentials {
                self.ended.push(LogoutReason::Evicted);
            }
        }
        let id = random::hex(&random::bytes::<32>());
        let csrf = random::hex(&random::bytes::<32>());
        self.map.insert(
            key(&id),
            Session {
                user,
                csrf: csrf.clone(),
                credentials,
                created: now,
                last: now,
            },
        );
        (id, csrf)
    }

    /// 有效的 session (並更新最後使用時間)；過期或帳密已換的刪除
    pub fn get(&mut self, id: &str, credentials: u64, now: SystemTime) -> Option<&Session> {
        let k = key(id);
        let ok = self
            .map
            .get(&k)
            .is_some_and(|s| alive(s, now, self.limits) && s.credentials == credentials);
        if !ok {
            self.map.remove(&k);
            return None;
        }
        let s = self.map.get_mut(&k)?;
        s.last = now;
        Some(s)
    }

    /// API 的驗證：`id` 的 session 有效 (否則 [`Denied::Login`])，且 `token` 與該 session 的 CSRF token
    /// 位元組完全相等 (常數時間比較；否則 [`Denied::Token`])。token 不符時不延長閒置時間；
    /// `poll` (背景輪詢) 通過時也不延長，只有使用者操作的請求才延長。
    pub fn authorize(
        &mut self,
        id: Option<&str>,
        token: Option<&[u8]>,
        poll: bool,
        credentials: u64,
        now: SystemTime,
    ) -> Result<Username, Denied> {
        let id = id.ok_or(Denied::Login)?;
        let k = key(id);
        let ok = self
            .map
            .get(&k)
            .is_some_and(|s| alive(s, now, self.limits) && s.credentials == credentials);
        if !ok {
            self.map.remove(&k);
            return Err(Denied::Login);
        }
        let s = self.map.get_mut(&k).ok_or(Denied::Login)?;
        if !token.is_some_and(|t| ct_eq(t, s.csrf.as_bytes())) {
            return Err(Denied::Token);
        }
        if !poll {
            s.last = now;
        }
        Ok(s.user.clone())
    }

    /// 這次請求會讓 session 因時間到而結束時的原因 (先呼叫，再 [`Sessions::authorize`])：
    /// 閒置 30 分鐘為 `Idle`，登入滿 12 小時為 `Expired`。帳密改變、不存在的 id 不算 (`None`)
    pub fn ending(&self, id: Option<&str>, credentials: u64, now: SystemTime) -> Option<LogoutReason> {
        end_reason(self.map.get(&key(id?))?, credentials, now, self.limits)
    }

    /// 已結束 (閒置、到期、帳密已換) 的 session 全部刪除；時間到的記下原因
    fn drop_dead(&mut self, credentials: u64, now: SystemTime) {
        let ended = &mut self.ended;
        self.map.retain(|_, s| {
            let keep = alive(s, now, self.limits) && s.credentials == credentials;
            if !keep && let Some(r) = end_reason(s, credentials, now, self.limits) {
                ended.push(r);
            }
            keep
        });
    }

    /// 重新登入時換掉請求帶來的 session：仍有效為 `Replaced`，時間到為 idle、expired
    pub fn replace(&mut self, id: &str, credentials: u64, now: SystemTime) {
        let Some(s) = self.map.remove(&key(id)) else { return };
        if s.credentials != credentials {
            return;
        }
        self.ended
            .push(end_reason(&s, credentials, now, self.limits).unwrap_or(LogoutReason::Replaced));
    }

    /// 順便清掉的 session 的結束原因與數量 (取出後清空)
    pub fn take_ended(&mut self) -> Vec<(LogoutReason, u16)> {
        let mut out: Vec<(LogoutReason, u16)> = Vec::new();
        for r in self.ended.drain(..) {
            match out.iter_mut().find(|(x, _)| *x == r) {
                Some((_, n)) => *n = n.saturating_add(1),
                None => out.push((r, 1)),
            }
        }
        out
    }

    /// 有效的 session：(是否為 `current`、登入後經過、最後操作後經過)，新登入的在前。不含 id 與 token
    pub fn list(&self, current: &str, credentials: u64, now: SystemTime) -> Vec<(bool, Duration, Duration)> {
        let me = key(current);
        let mut v: Vec<(bool, Duration, Duration)> = self
            .map
            .iter()
            .filter(|(_, s)| alive(s, now, self.limits) && s.credentials == credentials)
            .map(|(k, s)| {
                (
                    *k == me,
                    since(now, s.created).unwrap_or_default(),
                    since(now, s.last).unwrap_or_default(),
                )
            })
            .collect();
        v.sort_by_key(|e| e.1);
        v
    }

    /// `current` 以外的 session 全部刪除；回傳刪除的有效 session 數 (與 [`Sessions::list`] 一致)。
    /// 已結束的先刪除並記下原因 (idle、expired)，不算在回傳的數量內
    pub fn revoke_others(&mut self, current: &str, credentials: u64, now: SystemTime) -> usize {
        self.drop_dead(credentials, now);
        let me = key(current);
        let before = self.map.len();
        self.map.retain(|k, _| *k == me);
        before - self.map.len()
    }

    pub fn remove(&mut self, id: &str) {
        self.map.remove(&key(id));
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn set_cookie(&self, id: &str) -> String {
        format!("{}={id}; Secure; HttpOnly; SameSite=Strict; Path=/", self.cookie_name)
    }

    pub fn clear_cookie(&self) -> String {
        format!(
            "{}=; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age=0",
            self.cookie_name
        )
    }

    /// 請求中的 session id：cookie 必須正好出現一次、且是 64 個小寫 hex
    pub fn id_from(&self, headers: &HeaderMap) -> Option<String> {
        let mut found = None;
        // 以位元組比對：其他 localhost 應用的 cookie 可能含非 ASCII (例如 UTF-8)，不能讓整個 header 被當成無效
        for v in headers.get_all("cookie") {
            for pair in v.as_bytes().split(|&b| b == b';') {
                let pair = pair.trim_ascii();
                let Some(eq) = pair.iter().position(|&b| b == b'=') else {
                    continue;
                };
                let (name, value) = (&pair[..eq], &pair[eq + 1..]);
                if name == self.cookie_name.as_bytes() {
                    if found.is_some() {
                        return None;
                    }
                    found = Some(String::from_utf8_lossy(value).into_owned());
                }
            }
        }
        found.filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    }
}

/// `t` 之後經過的時間；時鐘倒退 (`now` 早於 `t`) 時為 `None`
fn since(now: SystemTime, t: SystemTime) -> Option<Duration> {
    now.duration_since(t).ok()
}

/// 以 wall clock 計時：主機睡眠時容器所在的 VM 暫停，monotonic 時鐘不前進，睡眠的時間也要算進閒置與登入時間。
/// 時鐘倒退時無法判斷經過多久，視為已失效 (fail closed)
fn alive(s: &Session, now: SystemTime, l: Limits) -> bool {
    since(now, s.last).is_some_and(|d| d < l.idle) && since(now, s.created).is_some_and(|d| d < l.max_age)
}

/// 時間到而結束的原因；仍有效或帳密已換 (不算登出) 為 `None`。時鐘倒退到登入之前為 `Expired`
fn end_reason(s: &Session, credentials: u64, now: SystemTime, l: Limits) -> Option<LogoutReason> {
    if s.credentials != credentials || alive(s, now, l) {
        return None;
    }
    Some(if since(now, s.created).is_none_or(|d| d >= l.max_age) {
        LogoutReason::Expired
    } else {
        LogoutReason::Idle
    })
}

/// 第 n 次連續失敗後要等待的時間：n ≥ 5 時 2^(n-5) 秒，最多 300 秒
pub fn wait_after(failures: u32) -> Duration {
    if failures < 5 {
        return Duration::ZERO;
    }
    let exp = failures - 5;
    let secs = if exp >= 9 { 300 } else { (1u64 << exp).min(300) };
    Duration::from_secs(secs)
}

/// 帳號上限 (超過時新的帳號共用一個計數，不讓記憶體無限成長)
const MAX_TRACKED: usize = 256;
const OVERFLOW: &str = "";
/// 表滿時可移除的條目：等待時間已過，且最後一次失敗超過這麼久 (= 等待時間的上限)
const STALE: Duration = Duration::from_secs(300);

/// 以帳號為單位的連續失敗次數
#[derive(Default)]
pub struct Backoff {
    map: HashMap<String, (u32, Instant)>,
}

impl Backoff {
    /// 這個帳號使用的那一格：已有條目或表未滿時用自己的，否則共用 [`OVERFLOW`]
    fn slot(&self, user: &str) -> String {
        if self.map.contains_key(user) || self.map.len() < MAX_TRACKED {
            user.to_string()
        } else {
            OVERFLOW.to_string()
        }
    }

    /// 表滿且帳號沒有條目時，移除等待時間已過、且最後一次失敗超過 [`STALE`] 的條目 (含 [`OVERFLOW`])
    fn prune(&mut self, user: &str, now: Instant) {
        if self.map.contains_key(user) || self.map.len() < MAX_TRACKED {
            return;
        }
        self.map.retain(|_, (n, at)| {
            let waited = now >= *at + wait_after(*n);
            !(waited && now.saturating_duration_since(*at) > STALE)
        });
    }

    /// 還要等多久才能再試 (不用等時為 `None`)
    pub fn retry_after(&mut self, user: &str, now: Instant) -> Option<Duration> {
        self.prune(user, now);
        let (n, at) = self.map.get(&self.slot(user))?;
        let until = *at + wait_after(*n);
        (now < until).then(|| until - now)
    }

    pub fn fail(&mut self, user: &str, now: Instant) {
        self.prune(user, now);
        let slot = self.slot(user);
        let e = self.map.entry(slot).or_insert((0, now));
        e.0 = e.0.saturating_add(1);
        e.1 = now;
    }

    /// 登入成功：清除這次實際使用的那一格 (共用 [`OVERFLOW`] 時清 [`OVERFLOW`])
    pub fn succeed(&mut self, user: &str) {
        let slot = self.slot(user);
        self.map.remove(&slot);
    }

    pub fn failures(&self, user: &str) -> u32 {
        self.map.get(&self.slot(user)).map_or(0, |e| e.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn user() -> Username {
        Username::parse("uran").unwrap()
    }

    #[test]
    fn ending_reasons_listing_and_revoking_others() {
        let mut s = Sessions::new();
        let t0 = SystemTime::now();
        let (a, _) = s.create(user(), 1, t0);
        let (b, _) = s.create(user(), 1, t0 + Duration::from_secs(1));
        // 有效時沒有結束原因；不存在的 id、帳密已換的也沒有
        assert_eq!(s.ending(Some(&a), 1, t0 + Duration::from_secs(60)), None);
        assert_eq!(s.ending(Some(&"0".repeat(64)), 1, t0 + IDLE), None);
        assert_eq!(s.ending(None, 1, t0 + IDLE), None);
        assert_eq!(s.ending(Some(&a), 2, t0 + IDLE), None);
        // 閒置剛好 30 分鐘：結束 (idle)；登入滿 12 小時：expired
        assert_eq!(s.ending(Some(&a), 1, t0 + IDLE), Some(LogoutReason::Idle));
        assert_eq!(s.ending(Some(&a), 1, t0 + IDLE - Duration::from_millis(1)), None);
        let list = s.list(&b, 1, t0 + Duration::from_secs(2));
        assert_eq!(list.len(), 2);
        // 新登入的在前；只有 b 是目前的
        assert_eq!(list[0], (true, Duration::from_secs(1), Duration::from_secs(1)));
        assert!(!list[1].0);
        assert_eq!(s.revoke_others(&b, 1, t0 + Duration::from_secs(2)), 1);
        assert_eq!(s.list(&b, 1, t0 + Duration::from_secs(2)).len(), 1);
        // 不存在的 id：全部刪除 (不會留下別人的)
        assert_eq!(s.revoke_others("x", 1, t0 + Duration::from_secs(2)), 1);
        assert!(s.is_empty());
        assert!(s.take_ended().is_empty(), "revoked sessions are counted by the caller");
        let mut s = Sessions::new();
        let (c, _) = s.create(user(), 1, t0);
        let mut t = t0;
        // 每 20 分鐘操作一次，12 小時後為 expired
        while t + Duration::from_secs(20 * 60) < t0 + MAX_AGE {
            t += Duration::from_secs(20 * 60);
            assert!(s.authorize(Some(&c), None, false, 1, t).is_err());
            s.map.get_mut(&key(&c)).unwrap().last = t;
        }
        assert_eq!(s.ending(Some(&c), 1, t0 + MAX_AGE), Some(LogoutReason::Expired));
    }

    /// 順便清掉的 session 一律留下原因：閒置、到期、超過上限、重新登入；帳密改變的不算；
    /// 登出其他 session 的數量只算有效的 (已結束的另記原因)
    #[test]
    fn sessions_cleared_on_the_side_leave_reasons() {
        let t0 = SystemTime::now();
        let s_ = Duration::from_secs;
        let mut s = Sessions::new();
        // 舊帳密的 session (帳密改變後失效：不算登出)
        let (stale_creds, _) = s.create(user(), 0, t0);
        let (idle, _) = s.create(user(), 1, t0);
        let (old, _) = s.create(user(), 1, t0 + s_(1));
        assert!(s.take_ended().is_empty());
        // old 一直有操作；idle 閒置超過 30 分鐘
        s.map.get_mut(&key(&old)).unwrap().last = t0 + IDLE;
        let t1 = t0 + IDLE + s_(10);
        let _ = s.create(user(), 1, t1);
        assert_eq!(s.take_ended(), [(LogoutReason::Idle, 1)]);
        assert!(s.ending(Some(&idle), 1, t1).is_none(), "already removed");
        assert!(!s.map.contains_key(&key(&stale_creds)));
        // 12 小時後的新登入：expired
        s.map.get_mut(&key(&old)).unwrap().last = t0 + MAX_AGE;
        let t2 = t0 + MAX_AGE + s_(1);
        let (cur, _) = s.create(user(), 1, t2);
        let ended = s.take_ended();
        assert!(ended.contains(&(LogoutReason::Expired, 1)), "{ended:?}");
        // 重新登入換掉仍有效的 session
        s.replace(&cur, 1, t2 + s_(1));
        assert_eq!(s.take_ended(), [(LogoutReason::Replaced, 1)]);
        s.replace(&cur, 1, t2 + s_(1));
        assert!(s.take_ended().is_empty(), "unknown ids leave nothing");
        // 超過上限：最舊的被淘汰
        let mut s = Sessions::new();
        for i in 0..MAX_SESSIONS + 3 {
            s.create(user(), 1, t0 + s_(i as u64));
        }
        assert_eq!(s.take_ended(), [(LogoutReason::Evicted, 3)]);
        // 登出其他 session：已閒置的另記 idle，不算在數量內
        let mut s = Sessions::new();
        let (a, _) = s.create(user(), 1, t0);
        let (b, _) = s.create(user(), 1, t0);
        let (c, _) = s.create(user(), 1, t0);
        for id in [&a, &b] {
            s.map.get_mut(&key(id)).unwrap().last = t0 + IDLE;
        }
        assert_eq!(s.revoke_others(&a, 1, t0 + IDLE + s_(1)), 1);
        assert_eq!(s.take_ended(), [(LogoutReason::Idle, 1)]);
        assert!(!s.map.contains_key(&key(&c)) && !s.map.contains_key(&key(&b)));
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn backoff_formula_exact_values() {
        let expected = [
            (0, 0),
            (1, 0),
            (4, 0),
            (5, 1),
            (6, 2),
            (7, 4),
            (8, 8),
            (9, 16),
            (10, 32),
            (11, 64),
            (12, 128),
            (13, 256),
            (14, 300),
            (15, 300),
            (100, 300),
            (u32::MAX, 300),
        ];
        for (n, secs) in expected {
            assert_eq!(wait_after(n), Duration::from_secs(secs), "n = {n}");
        }
    }

    #[test]
    fn backoff_per_account() {
        let t0 = Instant::now();
        let mut b = Backoff::default();
        for _ in 0..4 {
            b.fail("uran", t0);
            assert_eq!(b.retry_after("uran", t0), None, "no wait before the 5th failure");
        }
        b.fail("uran", t0);
        assert_eq!(b.retry_after("uran", t0), Some(Duration::from_secs(1)));
        assert_eq!(
            b.retry_after("uran", t0 + Duration::from_millis(400)),
            Some(Duration::from_millis(600))
        );
        assert_eq!(b.retry_after("uran", t0 + Duration::from_secs(1)), None);
        b.fail("uran", t0 + Duration::from_secs(1));
        assert_eq!(
            b.retry_after("uran", t0 + Duration::from_secs(1)),
            Some(Duration::from_secs(2))
        );
        // 其他帳號不受影響
        assert_eq!(b.retry_after("other", t0), None);
        assert_eq!(b.failures("uran"), 6);
        b.succeed("uran");
        assert_eq!(b.failures("uran"), 0);
        assert_eq!(b.retry_after("uran", t0 + Duration::from_secs(1)), None);
    }

    #[test]
    fn backoff_memory_is_bounded() {
        let t0 = Instant::now();
        let mut b = Backoff::default();
        for i in 0..MAX_TRACKED + 50 {
            b.fail(&format!("user{i}"), t0);
        }
        assert_eq!(b.map.len(), MAX_TRACKED + 1);
        // 溢出的帳號共用計數 (只會更嚴格)
        assert_eq!(b.failures("someone-new"), 50);
        assert_eq!(b.retry_after("someone-new", t0), Some(Duration::from_secs(300)));
    }

    /// 表滿時只移除「等待時間已過且最後失敗超過 300 秒」的條目
    #[test]
    fn backoff_prunes_stale_entries_when_full() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut b = Backoff::default();
        for i in 0..MAX_TRACKED - 1 {
            b.fail(&format!("u{i}"), t0);
        }
        for _ in 0..5 {
            b.fail("hot", t0 + s(100));
        }
        assert_eq!(b.map.len(), MAX_TRACKED);
        // t0 + 300：u* 最後失敗剛好 300 秒 (不是超過)，不移除 → 新帳號共用 OVERFLOW
        b.fail("x", t0 + s(300));
        assert_eq!(b.map.len(), MAX_TRACKED + 1);
        assert_eq!(b.failures("x"), 1);
        assert_eq!(b.failures("y"), 1, "shared overflow");
        // t0 + 301：u* (301 秒) 移除；hot (201 秒) 與 OVERFLOW (1 秒) 保留
        b.fail("z", t0 + s(301));
        assert_eq!(b.map.len(), 3);
        assert_eq!(b.failures("z"), 1);
        assert_eq!(b.failures("hot"), 5);
        assert_eq!(b.map.get(OVERFLOW), Some(&(1, t0 + s(300))));
        assert_eq!(b.failures("u0"), 0);
        // hot 的等待 (2^0 = 1 秒) 早已過
        assert_eq!(b.retry_after("hot", t0 + s(301)), None);
    }

    /// 等待時間未過的條目即使表滿也保留 (最後失敗超過 300 秒時等待一定已過：最多 300 秒)
    #[test]
    fn backoff_keeps_entries_still_waiting() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut b = Backoff::default();
        for i in 0..MAX_TRACKED - 1 {
            b.fail(&format!("u{i}"), t0 + s(1));
        }
        for _ in 0..14 {
            b.fail("locked", t0);
        }
        assert_eq!(b.retry_after("locked", t0 + s(299)), Some(s(1)));
        // t0 + 300：locked 剛好等完，但最後失敗沒有超過 300 秒 → 不移除；新帳號查詢也不移除
        assert_eq!(b.retry_after("new", t0 + s(300)), None);
        assert_eq!(b.map.len(), MAX_TRACKED);
        assert_eq!(b.failures("locked"), 14);
        // t0 + 300.5：locked 超過 300 秒 → 移除；u* (299.5 秒) 保留；new 用自己的格
        b.fail("new", t0 + Duration::from_millis(300_500));
        assert_eq!(b.failures("locked"), 0);
        assert_eq!(b.map.len(), MAX_TRACKED);
        assert!(b.map.contains_key("new"));
        assert!(!b.map.contains_key(OVERFLOW));
    }

    /// 登入成功時清除實際使用的那一格
    #[test]
    fn backoff_success_clears_the_slot_used() {
        let t0 = Instant::now();
        let mut b = Backoff::default();
        for i in 0..MAX_TRACKED {
            b.fail(&format!("u{i}"), t0);
        }
        for _ in 0..6 {
            b.fail("uran", t0);
        }
        assert_eq!(b.failures("uran"), 6);
        assert_eq!(b.retry_after("uran", t0), Some(Duration::from_secs(2)));
        // 共用 OVERFLOW 的帳號成功：清 OVERFLOW，其他條目不動
        b.succeed("uran");
        assert!(!b.map.contains_key(OVERFLOW));
        assert_eq!(b.failures("uran"), 0);
        assert_eq!(b.retry_after("uran", t0), None);
        assert_eq!(b.map.len(), MAX_TRACKED);
        // 有自己條目的帳號成功：只清自己的
        b.fail("uran", t0);
        b.succeed("u7");
        assert!(!b.map.contains_key("u7"));
        assert_eq!(b.map.get(OVERFLOW), Some(&(1, t0)));
        assert_eq!(b.map.len(), MAX_TRACKED);
    }

    #[test]
    fn configured_limits_apply_to_existing_sessions() {
        let t0 = SystemTime::now();
        let mut s = Sessions::new();
        let (id, _) = s.create(user(), 1, t0);
        let min = |m: u64| Duration::from_secs(m * 60);
        s.set_limits(Limits {
            idle: min(120),
            max_age: min(24 * 60),
        });
        // 預設會閒置登出的 30 分鐘，延長後仍有效；剛好 120 分鐘失效
        assert!(s.get(&id, 1, t0 + min(119)).is_some());
        let t1 = t0 + min(119);
        assert_eq!(s.ending(Some(&id), 1, t1 + min(120)), Some(LogoutReason::Idle));
        // 縮短：已存在的 session 立即套用
        let (id, _) = s.create(user(), 1, t0);
        s.set_limits(Limits {
            idle: min(5),
            max_age: min(60),
        });
        assert!(s.get(&id, 1, t0 + min(5)).is_none());
        let (id, _) = s.create(user(), 1, t0);
        let mut t = t0;
        while t + min(4) < t0 + min(60) {
            t += min(4);
            assert!(s.get(&id, 1, t).is_some());
        }
        assert_eq!(s.ending(Some(&id), 1, t0 + min(60)), Some(LogoutReason::Expired));
    }

    #[test]
    fn sessions_expire_when_idle_or_too_old() {
        let t0 = SystemTime::now();
        let mut s = Sessions::new();
        let (id, csrf) = s.create(user(), 1, t0);
        assert_eq!(id.len(), 64);
        assert_eq!(csrf.len(), 64);
        assert_ne!(id, csrf);
        assert_eq!(s.get(&id, 1, t0).unwrap().csrf, csrf);
        // 閒置：29 分 59 秒內有使用就延長
        let t1 = t0 + IDLE - Duration::from_secs(1);
        assert!(s.get(&id, 1, t1).is_some());
        assert!(s.get(&id, 1, t1 + IDLE - Duration::from_secs(1)).is_some());
        // 剛好閒置 30 分鐘：失效，且之後也不會復活
        let t2 = t1 + IDLE - Duration::from_secs(1);
        assert!(s.get(&id, 1, t2 + IDLE).is_none());
        assert!(s.get(&id, 1, t2).is_none());
        assert!(s.is_empty());

        // 最長 12 小時：一直有使用也會失效
        let (id, _) = s.create(user(), 1, t0);
        let mut t = t0;
        while t + Duration::from_secs(600) < t0 + MAX_AGE {
            t += Duration::from_secs(600);
            assert!(s.get(&id, 1, t).is_some());
        }
        assert!(s.get(&id, 1, t0 + MAX_AGE).is_none());
    }

    /// 繞過：以 wall clock 計時，睡眠 (VM 暫停) 後醒來的時間跳躍照算；時鐘倒退 (手動調時、NTP) 一律失效，
    /// 不能藉倒退的時鐘延長閒置或登入時間
    #[test]
    fn wall_clock_jumps_and_backward_clocks_fail_closed() {
        let t0 = SystemTime::now();
        let s_ = Duration::from_secs;
        // 睡了一整晚：醒來的第一個請求就是 401，原因依經過的時間
        let mut s = Sessions::new();
        let (id, csrf) = s.create(user(), 1, t0);
        let night = t0 + s_(8 * 3600);
        assert_eq!(s.ending(Some(&id), 1, night), Some(LogoutReason::Idle));
        assert_eq!(
            s.authorize(Some(&id), Some(csrf.as_bytes()), false, 1, night),
            Err(Denied::Login)
        );
        assert!(s.is_empty());
        // 時鐘倒退 1 秒到 1 天：authorize、get 都拒絕並刪除，list 不列出
        for back in [s_(1), s_(60), s_(86_400)] {
            let mut s = Sessions::new();
            let (id, csrf) = s.create(user(), 1, t0);
            let (other, _) = s.create(user(), 1, t0);
            let earlier = t0 - back;
            assert!(s.list(&id, 1, earlier).is_empty(), "{back:?}");
            assert_eq!(s.ending(Some(&id), 1, earlier), Some(LogoutReason::Expired));
            assert_eq!(
                s.authorize(Some(&id), Some(csrf.as_bytes()), false, 1, earlier),
                Err(Denied::Login)
            );
            assert!(s.get(&other, 1, earlier).is_none());
            assert!(s.is_empty());
            // 倒退後再回到原本的時間也不會復活
            assert_eq!(
                s.authorize(Some(&id), Some(csrf.as_bytes()), false, 1, t0),
                Err(Denied::Login)
            );
        }
        // 最後操作之後倒退 (登入之後)：閒置無法判斷，idle
        let mut s = Sessions::new();
        let (id, csrf) = s.create(user(), 1, t0);
        assert!(s.get(&id, 1, t0 + s_(600)).is_some());
        assert_eq!(s.ending(Some(&id), 1, t0 + s_(300)), Some(LogoutReason::Idle));
        assert_eq!(
            s.authorize(Some(&id), Some(csrf.as_bytes()), false, 1, t0 + s_(300)),
            Err(Denied::Login)
        );
        // 新登入時順便清掉倒退時鐘下的 session，記下原因
        let mut s = Sessions::new();
        s.create(user(), 1, t0);
        s.create(user(), 1, t0 - s_(10));
        assert_eq!(s.take_ended(), [(LogoutReason::Expired, 1)]);
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn authorize_needs_both_cookie_and_token() {
        let t0 = SystemTime::now();
        let mut s = Sessions::new();
        let (id, csrf) = s.create(user(), 1, t0);
        let (id2, csrf2) = s.create(user(), 1, t0);
        let ok = |s: &mut Sessions, id: Option<&str>, t: &[u8], at| s.authorize(id, Some(t), false, 1, at);
        assert_eq!(ok(&mut s, Some(&id), csrf.as_bytes(), t0), Ok(user()));
        // 只有 cookie、只有 token
        assert_eq!(s.authorize(Some(&id), None, false, 1, t0), Err(Denied::Token));
        assert_eq!(ok(&mut s, None, csrf.as_bytes(), t0), Err(Denied::Login));
        // token 的變形一律 403
        let upper = csrf.to_uppercase();
        let spaced = format!(" {csrf} ");
        let longer = format!("{csrf}0");
        for bad in [
            b"".as_slice(),
            upper.as_bytes(),
            spaced.as_bytes(),
            &csrf.as_bytes()[..63],
            longer.as_bytes(),
            csrf2.as_bytes(),
            id.as_bytes(),
        ] {
            assert_eq!(ok(&mut s, Some(&id), bad, t0), Err(Denied::Token), "{bad:?}");
        }
        // 不能用別的 session 的 token
        assert_eq!(ok(&mut s, Some(&id2), csrf.as_bytes(), t0), Err(Denied::Token));
        assert_eq!(ok(&mut s, Some(&id2), csrf2.as_bytes(), t0), Ok(user()));
    }

    #[test]
    fn wrong_tokens_do_not_extend_and_old_tokens_die_with_the_session() {
        let t0 = SystemTime::now();
        let mut s = Sessions::new();
        let (id, csrf) = s.create(user(), 1, t0);
        // token 錯誤的請求不延長閒置時間
        let t1 = t0 + IDLE - Duration::from_secs(1);
        assert_eq!(s.authorize(Some(&id), Some(b"x"), false, 1, t1), Err(Denied::Token));
        assert_eq!(
            s.authorize(Some(&id), Some(csrf.as_bytes()), false, 1, t0 + IDLE),
            Err(Denied::Login),
            "expired"
        );
        // 過期之後正確的 token 也是 401
        assert_eq!(
            s.authorize(Some(&id), Some(csrf.as_bytes()), false, 1, t0),
            Err(Denied::Login)
        );
        // 帳密改變、登出後
        let (id, csrf) = s.create(user(), 1, t0);
        assert_eq!(
            s.authorize(Some(&id), Some(csrf.as_bytes()), false, 2, t0),
            Err(Denied::Login)
        );
        let (id, csrf) = s.create(user(), 1, t0);
        s.remove(&id);
        assert_eq!(
            s.authorize(Some(&id), Some(csrf.as_bytes()), false, 1, t0),
            Err(Denied::Login)
        );
    }

    #[test]
    fn polling_alone_does_not_extend_the_idle_time() {
        let t0 = SystemTime::now();
        let mut s = Sessions::new();
        let (id, csrf) = s.create(user(), 1, t0);
        let poll = |s: &mut Sessions, at| s.authorize(Some(&id), Some(csrf.as_bytes()), true, 1, at);
        // 每 10 秒輪詢一次：通過驗證，但閒置時間仍從登入起算
        let mut t = t0;
        while t + Duration::from_secs(10) < t0 + IDLE {
            t += Duration::from_secs(10);
            assert_eq!(poll(&mut s, t), Ok(user()), "{:?}", t.duration_since(t0));
        }
        // 只有輪詢：登入後剛好 30 分鐘就 401 (輪詢與一般請求都一樣)
        assert_eq!(poll(&mut s, t0 + IDLE), Err(Denied::Login));
        assert_eq!(
            s.authorize(Some(&id), Some(csrf.as_bytes()), false, 1, t0 + IDLE),
            Err(Denied::Login),
            "已失效，一般請求也不能救回"
        );
        assert!(s.is_empty());
    }

    #[test]
    fn user_requests_extend_even_between_polls() {
        let t0 = SystemTime::now();
        let mut s = Sessions::new();
        let (id, csrf) = s.create(user(), 1, t0);
        let call = |s: &mut Sessions, poll, at| s.authorize(Some(&id), Some(csrf.as_bytes()), poll, 1, at);
        // 第 20 分鐘有一般請求：閒置改從這裡算
        let t1 = t0 + Duration::from_secs(20 * 60);
        assert_eq!(call(&mut s, false, t1), Ok(user()));
        // 之後只有輪詢：登入後 30 分鐘仍有效，到第 50 分鐘 (t1 + 30 分) 才 401
        assert_eq!(call(&mut s, true, t0 + IDLE), Ok(user()));
        assert_eq!(call(&mut s, true, t1 + IDLE - Duration::from_secs(1)), Ok(user()));
        assert_eq!(call(&mut s, true, t1 + IDLE), Err(Denied::Login));

        // token 錯誤的一般請求與輪詢都不延長
        let (id, csrf) = s.create(user(), 1, t0);
        let t1 = t0 + IDLE - Duration::from_secs(1);
        assert_eq!(s.authorize(Some(&id), Some(b"x"), true, 1, t1), Err(Denied::Token));
        assert_eq!(s.authorize(Some(&id), Some(b"x"), false, 1, t1), Err(Denied::Token));
        assert_eq!(
            s.authorize(Some(&id), Some(csrf.as_bytes()), false, 1, t0 + IDLE),
            Err(Denied::Login)
        );
    }

    #[test]
    fn sessions_end_when_credentials_change() {
        let t0 = SystemTime::now();
        let mut s = Sessions::new();
        let (id, _) = s.create(user(), 1, t0);
        assert!(s.get(&id, 2, t0).is_none());
        assert!(s.get(&id, 1, t0).is_none(), "removed");
    }

    #[test]
    fn session_count_is_bounded() {
        let t0 = SystemTime::now();
        let mut s = Sessions::new();
        let (first, _) = s.create(user(), 1, t0);
        for i in 1..=MAX_SESSIONS {
            s.create(user(), 1, t0 + Duration::from_secs(i as u64));
        }
        assert_eq!(s.len(), MAX_SESSIONS);
        assert!(
            s.get(&first, 1, t0 + Duration::from_secs(60)).is_none(),
            "oldest evicted"
        );
    }

    #[test]
    fn cookie_attributes() {
        let s = Sessions::new();
        let name = s.cookie_name().to_string();
        assert!(name.starts_with("__Host-uran-"));
        assert_eq!(name.len(), "__Host-uran-".len() + 16);
        assert_ne!(name, Sessions::new().cookie_name(), "random per start");
        let c = s.set_cookie("abc");
        assert_eq!(c, format!("{name}=abc; Secure; HttpOnly; SameSite=Strict; Path=/"));
        assert!(!c.contains("Max-Age") && !c.contains("Expires") && !c.contains("Domain"));
        assert_eq!(
            s.clear_cookie(),
            format!("{name}=; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age=0")
        );
    }

    #[test]
    fn cookie_parsing_is_strict() {
        let s = Sessions::new();
        let n = s.cookie_name().to_string();
        let id = "a".repeat(64);
        let hm = |vals: &[String]| {
            let mut m = HeaderMap::new();
            for v in vals {
                m.append("cookie", HeaderValue::from_str(v).unwrap());
            }
            m
        };
        assert_eq!(s.id_from(&hm(&[format!("{n}={id}")])), Some(id.clone()));
        assert_eq!(s.id_from(&hm(&[format!("x=1; {n}={id}; y=2")])), Some(id.clone()));
        for bad in [
            vec![format!("{n}={id}; {n}={id}")],
            vec![format!("{n}={id}"), format!("{n}={id}")],
            vec![format!("{n}={}", "A".repeat(64))],
            vec![format!("{n}={}", "a".repeat(63))],
            vec![format!("{n}=\"{id}\"")],
            vec![format!("{}={id}", n.to_uppercase())],
            vec![format!("__Host-uran-0000000000000000={id}")],
            vec![format!("uran={id}")],
            vec![],
        ] {
            assert_eq!(s.id_from(&hm(&bad)), None, "{bad:?}");
        }
        // 其他 localhost 應用的非 ASCII cookie (瀏覽器送原始 UTF-8) 不影響
        let mut m = HeaderMap::new();
        let mut raw = "lang=".as_bytes().to_vec();
        raw.extend_from_slice("日本語".as_bytes());
        raw.extend_from_slice(format!("; {n}={id}; x=\u{0080}").as_bytes());
        m.append("cookie", HeaderValue::from_bytes(&raw).unwrap());
        assert_eq!(s.id_from(&m), Some(id.clone()));
        // 自己的 cookie 值含非 ASCII：不符格式
        let mut m = HeaderMap::new();
        let mut raw = format!("{n}=").into_bytes();
        raw.extend_from_slice("ａ".repeat(64).as_bytes());
        m.append("cookie", HeaderValue::from_bytes(&raw).unwrap());
        assert_eq!(s.id_from(&m), None);
    }
}

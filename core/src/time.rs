//! 時間換算 (UTC)：epoch 毫秒、RFC 3339 (GitLab API 的時間格式) 與日期檔名。
//!
//! 只需要 UTC 與固定位移，不引入時間套件；演算法為 Howard Hinnant 的 days_from_civil。

use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const DAY_MS: i64 = 86_400_000;

/// 給人看的時間用的時區位移 (秒) 與 `+HHMM`：`--utc` 時為 0，否則為主機時區 (`date +%z`，讀不到時為 0)。
/// 每 [`DISPLAY_REFRESH`] 重讀一次 (常駐的 daemon 跨過夏令時間的切換後跟著改)
static DISPLAY: Mutex<Option<(Instant, i64, String)>> = Mutex::new(None);
/// 主機時區的重讀間隔
const DISPLAY_REFRESH: Duration = Duration::from_secs(3600);
/// 使用者指定 `--utc` (時間後面標 ` UTC`；主機本身在 UTC 時不標)
static FORCED_UTC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `--utc`：給人看的時間一律用 UTC (要在第一次顯示時間前呼叫)。
pub fn set_display_utc() {
    FORCED_UTC.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// `+HHMM`／`-HHMM` 才接受，其他輸出 (含錯誤) 一律忽略。
pub fn valid_tz(s: &str) -> Option<String> {
    let s = s.trim();
    let b = s.as_bytes();
    (b.len() == 5 && matches!(b[0], b'+' | b'-') && b[1..].iter().all(u8::is_ascii_digit) && offset_secs(s).is_some())
        .then(|| s.to_string())
}

/// `+HHMM`／`-HHMM` → 秒 (小時 0..=23、分鐘 0..=59)。
pub fn offset_secs(tz: &str) -> Option<i64> {
    let b = tz.as_bytes();
    if b.len() != 5 || !matches!(b[0], b'+' | b'-') || !b[1..].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let n = |i: usize| (b[i] - b'0') as i64;
    let (h, m) = (n(1) * 10 + n(2), n(3) * 10 + n(4));
    if h > 23 || m > 59 {
        return None;
    }
    let secs = h * 3600 + m * 60;
    Some(if b[0] == b'-' { -secs } else { secs })
}

fn read_tz() -> Option<String> {
    std::process::Command::new("date")
        .arg("+%z")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .and_then(|o| valid_tz(&String::from_utf8_lossy(&o.stdout)))
}

/// 排程用的主機時區位移 (秒) 與讀到它的時刻
static HOST_OFFSET: Mutex<Option<(i64, Option<i64>)>> = Mutex::new(None);
/// 排程的時區重讀間隔：以牆上時鐘算 (主機睡眠後 [`Instant`] 可能沒有前進)
const HOST_OFFSET_REFRESH_MS: i64 = 60_000;

/// 主機時區的位移 (秒)，給排程用：不受 `--utc` 影響；讀取失敗時沿用上次的值，從來沒讀到為 `None` (不能當成 UTC)
pub fn host_offset() -> Option<i64> {
    let mut h = HOST_OFFSET.lock().unwrap_or_else(|e| e.into_inner());
    let now = now_ms();
    if let Some((at, off)) = *h
        && (now - at).abs() < HOST_OFFSET_REFRESH_MS
    {
        return off;
    }
    let off = read_tz().and_then(|tz| offset_secs(&tz)).or(h.and_then(|(_, off)| off));
    *h = Some((now, off));
    off
}

/// 位移 `offset_s` 後的當地時間：1970-01-01 00:00 起的分鐘
pub fn wall_minutes(ms: i64, offset_s: i64) -> i64 {
    (ms.div_euclid(1000) + offset_s).div_euclid(60)
}

/// `at` 讀到的時區到 `now` 已超過 [`DISPLAY_REFRESH`]
fn stale(at: Instant, now: Instant) -> bool {
    now.saturating_duration_since(at) >= DISPLAY_REFRESH
}

/// 目前的 (位移秒數, `+HHMM`)：`--utc` 時固定為 UTC；否則讀過的值超過 [`DISPLAY_REFRESH`] 時重讀
fn display() -> (i64, String) {
    if FORCED_UTC.load(std::sync::atomic::Ordering::Relaxed) {
        return (0, "+0000".into());
    }
    let mut d = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if let Some((at, off, tz)) = d.as_ref()
        && !stale(*at, now)
    {
        return (*off, tz.clone());
    }
    let tz = read_tz().unwrap_or_else(|| "+0000".into());
    let off = offset_secs(&tz).unwrap_or(0);
    *d = Some((now, off, tz.clone()));
    (off, tz)
}

/// 給人看的時區 (`+HHMM`)。
pub fn display_tz() -> String {
    display().1
}

/// `YYYY-MM-DD HH:MM` (位移 `offset_s` 後的當地時間)。
pub fn local(ms: i64, offset_s: i64) -> String {
    let t = ms.div_euclid(1000) + offset_s;
    let (y, m, d) = civil_from_days(t.div_euclid(86_400));
    let sec = t.rem_euclid(86_400);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", sec / 3600, sec % 3600 / 60)
}

/// `YYYY-MM-DD HH:MM:SS` (位移 `offset_s` 後的當地時間)。
pub fn local_secs(ms: i64, offset_s: i64) -> String {
    let t = ms.div_euclid(1000) + offset_s;
    format!("{}:{:02}", local(ms, offset_s), t.rem_euclid(60))
}

/// 給人看的時區位移 (秒)：主機時區，`--utc` 時為 0。
pub fn display_offset() -> i64 {
    display().0
}

/// 相對時間：`just now`、`3 min ago`、`in 2 h`、`5 days ago` (無條件捨去)。
pub fn relative(ms: i64, now_ms: i64) -> String {
    let d = now_ms - ms;
    let a = d.unsigned_abs() / 1000;
    let v = match a {
        0..60 => return "just now".into(),
        60..3600 => format!("{} min", a / 60),
        3600..172_800 => format!("{} h", a / 3600),
        _ => format!("{} days", a / 86_400),
    };
    if d >= 0 { format!("{v} ago") } else { format!("in {v}") }
}

/// 顯示時間用的「現在」與時區 (測試可自行建立)。
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    pub now_ms: i64,
    pub offset_s: i64,
    pub utc: bool,
}

impl Clock {
    /// 現在、主機時區 (`--utc` 時為 UTC)。
    pub fn now() -> Self {
        let (offset_s, tz) = display();
        Self {
            now_ms: now_ms(),
            offset_s,
            utc: FORCED_UTC.load(std::sync::atomic::Ordering::Relaxed) && tz == "+0000",
        }
    }

    /// `2026-12-02 11:14 (3 min ago)`
    pub fn at(&self, ms: i64) -> String {
        friendly_at(ms, self.now_ms, self.offset_s, self.utc)
    }
}

/// 給人看的時間：`2026-12-02 11:14 (3 min ago)` (主機時區；`--utc` 時加 ` UTC`)。
pub fn friendly(ms: i64) -> String {
    Clock::now().at(ms)
}

pub fn friendly_at(ms: i64, now_ms: i64, offset_s: i64, utc: bool) -> String {
    format!(
        "{}{} ({})",
        local(ms, offset_s),
        if utc { " UTC" } else { "" },
        relative(ms, now_ms)
    )
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 西元日期 → 1970-01-01 起的天數。
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 天數 → 西元日期。
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { yoe + era * 400 + 1 } else { yoe + era * 400 }, m, d)
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `YYYY-MM-DD` (UTC)。
pub fn date(ms: i64) -> String {
    let (y, m, d) = civil_from_days(ms.div_euclid(DAY_MS));
    format!("{y:04}-{m:02}-{d:02}")
}

/// `YYYY-MM-DDTHH:MM:SS.mmmZ`。
pub fn rfc3339(ms: i64) -> String {
    let rem = ms.rem_euclid(DAY_MS);
    format!(
        "{}T{:02}:{:02}:{:02}.{:03}Z",
        date(ms),
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000
    )
}

fn num(s: &str) -> Option<u32> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

/// 解析 RFC 3339：`2026-11-07T10:00:00Z`、`.123Z`、`+08:00`；格式錯誤為 `None` (呼叫端拒絕)。
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let y = num(s.get(0..4)?)? as i64;
    let mo = num(s.get(5..7)?)?;
    let d = num(s.get(8..10)?)?;
    let h = num(s.get(11..13)?)?;
    let mi = num(s.get(14..16)?)?;
    let se = num(s.get(17..19)?)?;
    if !(1..=12).contains(&mo) || d == 0 || d > days_in_month(y, mo) || h > 23 || mi > 59 || se > 59 {
        return None;
    }
    let mut rest = s.get(19..)?;
    let mut frac_ms = 0i64;
    if let Some(r) = rest.strip_prefix('.') {
        let n = r.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 {
            return None;
        }
        let digits = &r[..n];
        frac_ms = format!("{:0<3}", &digits[..n.min(3)]).parse().ok()?;
        rest = &r[n..];
    }
    let offset_min: i64 = match rest {
        "Z" | "z" => 0,
        _ => {
            let ob = rest.as_bytes();
            if ob.len() != 6 || !matches!(ob[0], b'+' | b'-') || ob[3] != b':' {
                return None;
            }
            let oh = num(&rest[1..3])? as i64;
            let om = num(&rest[4..6])? as i64;
            if oh > 23 || om > 59 {
                return None;
            }
            let v = oh * 60 + om;
            if ob[0] == b'-' { -v } else { v }
        }
    };
    let days = days_from_civil(y, mo, d);
    let secs = days * 86_400 + h as i64 * 3600 + mi as i64 * 60 + se as i64 - offset_min * 60;
    Some(secs * 1000 + frac_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 主機時區每小時重讀：3599 秒內沿用，滿 3600 秒重讀 (時鐘倒退時沿用)
    #[test]
    fn display_tz_is_refreshed_hourly() {
        let at = Instant::now();
        assert!(!stale(at, at));
        assert!(!stale(at, at + Duration::from_secs(3599)));
        assert!(stale(at, at + Duration::from_secs(3600)));
        assert!(!stale(at + Duration::from_secs(10), at));
        let (off, tz) = display();
        assert_eq!(offset_secs(&tz), Some(off));
    }

    #[test]
    fn civil_conversion_known_values() {
        // 獨立驗算：1970-01-01 = 0；2000-03-01 = 11017；2026-11-07 = 20764
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(2026, 11, 7), 20_764);
        assert_eq!(days_from_civil(1969, 12, 31), -1);
        for z in [-1000, -1, 0, 59, 11_016, 11_017, 20_764, 100_000] {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
        }
        assert_eq!(civil_from_days(20_764), (2026, 11, 7));
    }

    #[test]
    fn format_dates() {
        // 1_794_039_723_456 ms = 2026-11-07T08:22:03.456Z (20764 天 × 86400 + 30123 秒)
        assert_eq!(date(1_794_039_723_456), "2026-11-07");
        assert_eq!(rfc3339(1_794_039_723_456), "2026-11-07T08:22:03.456Z");
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(date(-1), "1969-12-31");
    }

    #[test]
    fn parse_variants() {
        let base = 1_794_039_723_000;
        assert_eq!(parse_rfc3339("2026-11-07T08:22:03Z"), Some(base));
        assert_eq!(parse_rfc3339("2026-11-07T08:22:03.456Z"), Some(base + 456));
        assert_eq!(parse_rfc3339("2026-11-07T08:22:03.4Z"), Some(base + 400));
        assert_eq!(parse_rfc3339("2026-11-07T08:22:03.456789Z"), Some(base + 456));
        assert_eq!(parse_rfc3339("2026-11-07T16:22:03.456+08:00"), Some(base + 456));
        assert_eq!(parse_rfc3339("2026-11-07T03:22:03-05:00"), Some(base));
        assert_eq!(
            parse_rfc3339("2024-02-29T00:00:00Z"),
            Some(days_from_civil(2024, 2, 29) * DAY_MS)
        );
    }

    #[test]
    fn parse_rejects_malformed() {
        for s in [
            "",
            "2026-11-07",
            "2026-11-07 08:22:03Z",
            "2026-13-07T08:22:03Z",
            "2026-02-29T08:22:03Z",
            "2026-11-31T08:22:03Z",
            "2026-11-07T24:00:00Z",
            "2026-11-07T08:22:03",
            "2026-11-07T08:22:03.Z",
            "2026-11-07T08:22:03+0800",
            "2026-11-07T08:22:03+08:00x",
            "+026-11-07T08:22:03Z",
            "2026-1a-07T08:22:03Z",
            "２026-11-07T08:22:03Z",
        ] {
            assert_eq!(parse_rfc3339(s), None, "{s:?}");
        }
    }

    /// 2026-12-02T03:14:15Z = 20789 天 × 86400 + 11655 秒 (days_from_civil(2026, 12, 2) = 20789，獨立驗算)
    #[test]
    fn friendly_times() {
        assert_eq!(days_from_civil(2026, 12, 2), 20_789);
        let t = 20_789 * DAY_MS + 11_655_000;
        assert_eq!(local(t, 0), "2026-12-02 03:14");
        assert_eq!(local(t, 8 * 3600), "2026-12-02 11:14");
        // 跨日、負位移
        assert_eq!(local(t, 21 * 3600), "2026-12-03 00:14");
        assert_eq!(local(t, -(3 * 3600 + 30 * 60)), "2026-12-01 23:44");
        // 相對時間的邊界 (59 秒、60 秒、59 分、60 分、47 小時、48 小時)
        for (d, want) in [
            (0, "just now"),
            (59_999, "just now"),
            (60_000, "1 min ago"),
            (3_599_999, "59 min ago"),
            (3_600_000, "1 h ago"),
            (172_799_999, "47 h ago"),
            (172_800_000, "2 days ago"),
            (-120_000, "in 2 min"),
            (-86_400_000, "in 24 h"),
        ] {
            assert_eq!(relative(t, t + d), want, "{d}");
        }
        assert_eq!(
            friendly_at(t, t + 180_000, 8 * 3600, false),
            "2026-12-02 11:14 (3 min ago)"
        );
        assert_eq!(friendly_at(t, t, 0, true), "2026-12-02 03:14 UTC (just now)");
        // 時區字串
        assert_eq!(offset_secs("+0800"), Some(28_800));
        assert_eq!(offset_secs("-0530"), Some(-19_800));
        for bad in ["", "0800", "+08:00", "+080", "+2400", "+0860", "+08a0"] {
            assert_eq!(offset_secs(bad), None, "{bad}");
            assert_eq!(valid_tz(bad), None, "{bad}");
        }
        assert_eq!(valid_tz("+0800\n").as_deref(), Some("+0800"));
    }
}

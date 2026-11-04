//! 時間計算：Unix 時間與日期互轉、時區位移、查詢區間。
//!
//! 只處理固定位移 (例如 `+0800`)，不處理夏令時間；日期換算採 Howard Hinnant 的 civil 演算法，
//! 適用公元前後任意日期 (proleptic Gregorian)。

/// 公曆日期。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: i64,
    pub month: u32,
    pub day: u32,
}

/// 1970-01-01 起算的天數。
pub fn days_from_civil(d: Date) -> i64 {
    let y = if d.month <= 2 { d.year - 1 } else { d.year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400; // [0, 399]
    let m = i64::from(d.month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d.day) - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146_097 + doe - 719_468
}

/// `days_from_civil` 的反函數。
pub fn civil_from_days(z: i64) -> Date {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    Date { year, month, day }
}

/// 星期：0 = 星期一 … 6 = 星期日 (ISO 8601)。
pub fn weekday(days: i64) -> i64 {
    // 1970-01-01 是星期四 (ISO 3)
    (days + 3).rem_euclid(7)
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

fn digits(s: &str) -> Option<u32> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok())?
}

/// `YYYY-MM-DD`，檢查月份與日期範圍 (含閏年)。
pub fn parse_date(s: &str) -> Option<Date> {
    let mut it = s.split('-');
    let (y, m, d) = (it.next()?, it.next()?, it.next()?);
    if it.next().is_some() || y.len() != 4 || m.len() != 2 || d.len() != 2 {
        return None;
    }
    let date = Date {
        year: i64::from(digits(y)?),
        month: digits(m)?,
        day: digits(d)?,
    };
    ((1..=12).contains(&date.month) && (1..=days_in_month(date.year, date.month)).contains(&date.day)).then_some(date)
}

/// 時區位移 `+HHMM`、`-HHMM` 或 `+HH:MM`，回傳秒數；範圍 ±14:00。
pub fn parse_offset(s: &str) -> Option<i64> {
    let (sign, rest) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => return None,
    };
    let rest = rest.replacen(':', "", 1);
    // 先確認是 ASCII 再切 (非 ASCII 會讓 byte 切片落在字元中間)
    if rest.len() != 4 || !rest.is_ascii() {
        return None;
    }
    let (h, m) = (i64::from(digits(&rest[..2])?), i64::from(digits(&rest[2..])?));
    (h <= 14 && m < 60 && h * 60 + m <= 14 * 60).then_some(sign * (h * 3600 + m * 60))
}

/// RFC 3339 UTC 時間 `YYYY-MM-DDTHH:MM:SS[.fff]Z` 轉 Unix 毫秒 (Portia 的 `ts`)。
pub fn parse_rfc3339_utc_ms(s: &str) -> Option<i64> {
    let s = s.strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let date = parse_date(date)?;
    let (hms, frac) = match time.split_once('.') {
        Some((hms, frac)) => (hms, frac),
        None => (time, ""),
    };
    let mut it = hms.split(':');
    let (h, m, sec) = (digits(it.next()?)?, digits(it.next()?)?, digits(it.next()?)?);
    if it.next().is_some() || h > 23 || m > 59 || sec > 60 {
        return None;
    }
    let ms = if frac.is_empty() {
        0
    } else {
        // 先確認全是 ASCII 數字再切 (非 ASCII 會讓 byte 切片落在字元中間)
        if !frac.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let f = &frac[..frac.len().min(3)];
        i64::from(digits(f)?) * 10_i64.pow(3 - f.len() as u32)
    };
    Some((days_from_civil(date) * 86_400 + i64::from(h * 3600 + m * 60 + sec)) * 1000 + ms)
}

/// 查詢區間 `[start, end)`，Unix 毫秒。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub start_ms: i64,
    pub end_ms: i64,
}

impl Range {
    pub fn contains(&self, ms: i64) -> bool {
        (self.start_ms..self.end_ms).contains(&ms)
    }
}

/// 某時刻在指定時區的當地日期 (以 1970-01-01 起算的天數表示)。
fn local_days(now_ms: i64, offset_s: i64) -> i64 {
    (now_ms.div_euclid(1000) + offset_s).div_euclid(86_400)
}

fn local_midnight_ms(days: i64, offset_s: i64) -> i64 {
    (days * 86_400 - offset_s) * 1000
}

/// `today`：當地今天 00:00 起；`week`：當地本週一 00:00 起；`YYYY-MM-DD`：該日 00:00 起。
/// `until` 為該日 (含) 結束；省略時到 `now`。
pub fn range(since: &str, until: Option<&str>, now_ms: i64, offset_s: i64) -> Option<Range> {
    let today = local_days(now_ms, offset_s);
    let start_days = match since {
        "today" => today,
        "week" => today - weekday(today),
        "all" => {
            return Some(Range {
                start_ms: i64::MIN,
                end_ms: end_of(until, now_ms, offset_s)?,
            });
        }
        date => days_from_civil(parse_date(date)?),
    };
    let start_ms = local_midnight_ms(start_days, offset_s);
    let end_ms = end_of(until, now_ms, offset_s)?;
    (start_ms < end_ms).then_some(Range { start_ms, end_ms })
}

fn end_of(until: Option<&str>, now_ms: i64, offset_s: i64) -> Option<i64> {
    match until {
        None => Some(now_ms + 1),
        Some(d) => Some(local_midnight_ms(days_from_civil(parse_date(d)?) + 1, offset_s)),
    }
}

/// Unix 毫秒在指定時區的 `YYYY-MM-DD HH:MM:SS`。
pub fn format_local(ms: i64, offset_s: i64) -> String {
    let secs = ms.div_euclid(1000) + offset_s;
    let d = civil_from_days(secs.div_euclid(86_400));
    let t = secs.rem_euclid(86_400);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        d.year,
        d.month,
        d.day,
        t / 3600,
        t % 3600 / 60,
        t % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i64, month: u32, day: u32) -> Date {
        Date { year, month, day }
    }

    // 以下數值皆以 `date -u -d <日期> +%s` 除以 86400 獨立驗算
    #[test]
    fn known_day_numbers() {
        for (d, n) in [
            (date(1970, 1, 1), 0),
            (date(1969, 12, 31), -1),
            (date(2000, 2, 29), 11_016),
            (date(2000, 3, 1), 11_017),
            (date(1900, 3, 1), -25_508),
            (date(2024, 2, 29), 19_782),
            (date(2026, 11, 4), 20_761),
            (date(2038, 1, 19), 24_855),
            (date(1600, 1, 1), -135_140),
        ] {
            assert_eq!(days_from_civil(d), n, "{d:?}");
            assert_eq!(civil_from_days(n), d, "{n}");
        }
    }

    #[test]
    fn round_trip_over_wide_range() {
        for n in -800_000..800_000 {
            assert_eq!(days_from_civil(civil_from_days(n)), n);
        }
    }

    #[test]
    fn weekdays() {
        assert_eq!(weekday(0), 3); // 1970-01-01 星期四
        assert_eq!(weekday(20_761), 2); // 2026-11-04 星期三
        assert_eq!(weekday(20_759), 0); // 2026-11-02 星期一
        assert_eq!(weekday(-1), 2); // 1969-12-31 星期三
    }

    #[test]
    fn date_parsing_validates_ranges() {
        assert_eq!(parse_date("2026-11-04"), Some(date(2026, 11, 4)));
        assert_eq!(parse_date("2024-02-29"), Some(date(2024, 2, 29)));
        assert_eq!(parse_date("2000-02-29"), Some(date(2000, 2, 29)));
        for bad in [
            "2023-02-29",
            "1900-02-29",
            "2026-13-01",
            "2026-00-10",
            "2026-04-31",
            "2026-1-01",
            "26-11-04",
            "2026-11-04x",
            "2026/11/04",
            "+026-11-04",
            "",
            "2026-11",
            "2026-11-04-01",
        ] {
            assert_eq!(parse_date(bad), None, "{bad}");
        }
    }

    #[test]
    fn offsets() {
        assert_eq!(parse_offset("+0800"), Some(28_800));
        assert_eq!(parse_offset("+08:00"), Some(28_800));
        assert_eq!(parse_offset("-0530"), Some(-19_800));
        assert_eq!(parse_offset("+0000"), Some(0));
        assert_eq!(parse_offset("+1400"), Some(50_400));
        for bad in [
            "0800", "+800", "+08000", "+1401", "+1500", "+0860", "+ab00", "", "+", "+08:0:0",
        ] {
            assert_eq!(parse_offset(bad), None, "{bad}");
        }
    }

    #[test]
    fn rfc3339_to_ms() {
        // date -u -d 2026-10-28T01:23:45Z +%s → 1793150625
        assert_eq!(
            parse_rfc3339_utc_ms("2026-10-28T01:23:45.678Z"),
            Some(1_793_150_625_678)
        );
        assert_eq!(parse_rfc3339_utc_ms("2026-10-28T01:23:45Z"), Some(1_793_150_625_000));
        assert_eq!(parse_rfc3339_utc_ms("2026-10-28T01:23:45.6Z"), Some(1_793_150_625_600));
        assert_eq!(
            parse_rfc3339_utc_ms("2026-10-28T01:23:45.123456Z"),
            Some(1_793_150_625_123)
        );
        for bad in [
            "2026-10-28T01:23:45",
            "2026-10-28 01:23:45Z",
            "2026-10-28T24:00:00Z",
            "2026-10-28T01:60:00Z",
            "x",
        ] {
            assert_eq!(parse_rfc3339_utc_ms(bad), None, "{bad}");
        }
    }

    // 現在：2026-11-04 17:00:00 UTC = 2026-11-05 01:00:00 +0800 (星期四)
    const NOW: i64 = 1_793_811_600_000;

    #[test]
    fn today_and_week_in_taipei() {
        let r = range("today", None, NOW, 28_800).unwrap();
        // 2026-11-05 00:00 +0800 = 2026-11-04 16:00 UTC = 1793808000
        assert_eq!(r.start_ms, 1_793_808_000_000);
        assert_eq!(r.end_ms, NOW + 1);
        let w = range("week", None, NOW, 28_800).unwrap();
        // 週一 2026-11-02 00:00 +0800 = 2026-11-01 16:00 UTC = 1793548800
        assert_eq!(w.start_ms, 1_793_548_800_000);
    }

    #[test]
    fn today_in_utc_differs_from_taipei() {
        // UTC 的今天仍是 2026-11-04 (星期三)，本週一為 2026-11-02 00:00 UTC = 1793577600
        assert_eq!(range("today", None, NOW, 0).unwrap().start_ms, 1_793_750_400_000);
        assert_eq!(range("week", None, NOW, 0).unwrap().start_ms, 1_793_577_600_000);
    }

    #[test]
    fn explicit_dates_and_bounds() {
        let r = range("2026-11-01", Some("2026-11-02"), NOW, 28_800).unwrap();
        assert_eq!(r.start_ms, 1_793_462_400_000); // 2026-11-01 00:00 +0800
        assert_eq!(r.end_ms, 1_793_635_200_000); // 2026-11-03 00:00 +0800
        assert!(r.contains(r.start_ms));
        assert!(!r.contains(r.end_ms));
        assert!(range("2026-11-03", Some("2026-11-01"), NOW, 0).is_none());
        assert!(range("yesterday", None, NOW, 0).is_none());
        assert!(range("2026-02-30", None, NOW, 0).is_none());
        assert_eq!(range("all", None, NOW, 0).unwrap().start_ms, i64::MIN);
    }

    #[test]
    fn local_formatting() {
        assert_eq!(format_local(NOW, 28_800), "2026-11-05 01:00:00");
        assert_eq!(format_local(NOW, 0), "2026-11-04 17:00:00");
        assert_eq!(format_local(0, -3600), "1969-12-31 23:00:00");
    }
}

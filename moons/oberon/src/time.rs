//! RFC 3339 (GitLab 的時間格式) → unix 毫秒。

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn num(s: &str) -> Option<i64> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

/// `YYYY-MM-DDTHH:MM:SS[.fff](Z|±HH:MM)`；其他格式為 `None`。
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.len() < 20 || !s.is_char_boundary(10) || !s.is_char_boundary(19) {
        return None;
    }
    let (date, rest) = s.split_at(10);
    let b = date.as_bytes();
    if b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, mo, d) = (num(&date[0..4])?, num(&date[5..7])?, num(&date[8..10])?);
    let rest = rest.strip_prefix(['T', 't', ' '])?;
    let (hms, mut tail) = rest.split_at(8);
    let hb = hms.as_bytes();
    if hb[2] != b':' || hb[5] != b':' {
        return None;
    }
    let (h, mi, sec) = (num(&hms[0..2])?, num(&hms[3..5])?, num(&hms[6..8])?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let mut ms = 0;
    if let Some(frac) = tail.strip_prefix('.') {
        let n = frac.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 {
            return None;
        }
        let digits = &frac[..n];
        ms = num(&format!("{:0<3}", &digits[..n.min(3)]))?;
        tail = &frac[n..];
    }
    let offset = match tail {
        "Z" | "z" => 0,
        t if t.len() == 6 && t.is_ascii() && (t.starts_with('+') || t.starts_with('-')) && &t[3..4] == ":" => {
            let v = num(&t[1..3])? * 3600 + num(&t[4..6])? * 60;
            if t.starts_with('-') { -v } else { v }
        }
        _ => return None,
    };
    let secs = days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + sec - offset;
    Some(secs * 1000 + ms)
}

/// unix 毫秒 → `YYYY-MM-DDTHH:MM:SSZ` (GitLab API 的時間參數；毫秒捨去)
pub fn rfc3339(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, sec) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        sec / 3600,
        sec / 60 % 60,
        sec % 60
    )
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_times_for_gitlab() {
        // date -u -d @<秒> +%FT%TZ
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_794_009_600_123), "2026-11-07T00:00:00Z");
        assert_eq!(rfc3339(1_709_210_096_999), "2024-02-29T12:34:56Z");
        assert_eq!(rfc3339(1_735_689_599_000), "2024-12-31T23:59:59Z");
        assert_eq!(rfc3339(4_107_542_400_000), "2100-03-01T00:00:00Z");
        for ms in [951_782_400_000, 1_798_761_599_000, 1_803_859_200_000] {
            assert_eq!(parse_rfc3339(&rfc3339(ms)), Some(ms));
        }
    }

    #[test]
    fn parses_gitlab_times() {
        // date -u -d 2026-11-07T00:00:00Z +%s → 1794009600
        assert_eq!(parse_rfc3339("2026-11-07T00:00:00Z"), Some(1_794_009_600_000));
        assert_eq!(parse_rfc3339("2026-11-07T08:00:00.123+08:00"), Some(1_794_009_600_123));
        assert_eq!(parse_rfc3339("2026-11-06T19:00:00.5-05:00"), Some(1_794_009_600_500));
        // date -u -d 1970-01-01T00:00:00Z +%s → 0
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        for bad in [
            "",
            "2026-11-07",
            "2026-13-01T00:00:00Z",
            "2026-11-07T00:00:00",
            "x026-11-07T00:00:00Z",
            "2026-11-07T00:00:00+0800",
            "２０２６-11-07T00:00:00Z",
            "2026-11-07T00:00:00+€00",
            "2026-11-07T00:00:00.1€",
        ] {
            assert_eq!(parse_rfc3339(bad), None, "{bad}");
        }
    }
}

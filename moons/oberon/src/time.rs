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

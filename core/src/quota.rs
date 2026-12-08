//! Claude 訂閱的用量配額 (statusLine 的 `rate_limits`)：agent 容器的 `/opt/uran/hooks/statusline` 經 miranda
//! (`POST /hook/quota`) 回報，core 檢查後存最新一筆到 `state/quota.json`，WebUI 的狀態列顯示 (op `quota.get`)。
//! agent 可以偽造或不送：只用於顯示，不作為任何決定的依據 (docs/architecture.md)。

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::home::Home;

pub const FILE: &str = "quota.json";

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub used_percentage: f64,
    /// epoch 秒
    pub resets_at: u64,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub five_hour: Option<Window>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seven_day: Option<Window>,
}

/// 存下的一筆：回報的 agent 與時間 (epoch 秒)
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Stored {
    pub agent: String,
    pub updated: u64,
    #[serde(flatten)]
    pub report: Report,
}

impl Report {
    /// 至少一個區間；百分比 0..=100；重置時間在 `now` 前 1 小時到後 8 天之間 (每週的區間最長 7 天)
    pub fn check(&self, now: u64) -> Result<()> {
        let ok = |w: &Window, max: u64| {
            w.used_percentage.is_finite()
                && (0.0..=100.0).contains(&w.used_percentage)
                && w.resets_at.saturating_add(3600) >= now
                && w.resets_at <= now.saturating_add(max)
        };
        let five = self.five_hour.as_ref().is_none_or(|w| ok(w, 6 * 3600));
        let week = self.seven_day.as_ref().is_none_or(|w| ok(w, 8 * 86400));
        if (self.five_hour.is_some() || self.seven_day.is_some()) && five && week {
            Ok(())
        } else {
            Err(Error::new("invalid quota report"))
        }
    }
}

fn path(home: &Home) -> std::path::PathBuf {
    home.path(crate::home::STATE).join(FILE)
}

/// 檢查後覆寫最新一筆；沒有回報的區間沿用前一筆 (重置時間還沒過的)
pub fn record(home: &Home, agent: &str, report: Report, now: u64) -> Result<()> {
    report.check(now)?;
    let prev = load(home);
    let keep = |w: Option<Window>, old: Option<&Window>| w.or_else(|| old.filter(|o| o.resets_at >= now).cloned());
    let report = Report {
        five_hour: keep(
            report.five_hour,
            prev.as_ref().and_then(|p| p.report.five_hour.as_ref()),
        ),
        seven_day: keep(
            report.seven_day,
            prev.as_ref().and_then(|p| p.report.seven_day.as_ref()),
        ),
    };
    let s = Stored {
        agent: agent.to_string(),
        updated: now,
        report,
    };
    let body = serde_json::to_vec(&s).map_err(|e| Error::new(format!("quota: {e}")))?;
    crate::home::write_atomic(&path(home), &body)
}

/// 最新一筆；沒有、讀不到或格式不對時為 `None`
pub fn load(home: &Home) -> Option<Stored> {
    let bytes = std::fs::read(path(home)).ok()?;
    if bytes.len() > 4096 {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_796_600_000;

    fn w(p: f64, r: u64) -> Option<Window> {
        Some(Window {
            used_percentage: p,
            resets_at: r,
        })
    }

    #[test]
    fn reports_are_checked_against_now() {
        let r = |five, week| Report {
            five_hour: five,
            seven_day: week,
        };
        assert!(r(w(42.0, NOW + 3600), w(10.0, NOW + 86400 * 3)).check(NOW).is_ok());
        assert!(r(w(0.0, NOW - 60), None).check(NOW).is_ok(), "just reset");
        for bad in [
            r(None, None),
            r(w(-0.1, NOW + 60), None),
            r(w(100.5, NOW + 60), None),
            r(w(f64::NAN, NOW + 60), None),
            r(w(1.0, NOW - 7200), None),
            r(w(1.0, NOW + 7 * 3600), None),
            r(None, w(1.0, NOW + 9 * 86400)),
            r(w(1.0, u64::MAX), None),
        ] {
            assert!(bad.check(NOW).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn latest_is_stored_and_missing_windows_are_kept() {
        let t = tempfile::tempdir().unwrap();
        let home = Home::open_at(&t.path().join("u")).unwrap();
        assert!(load(&home).is_none());
        let both = Report {
            five_hour: w(42.0, NOW + 3600),
            seven_day: w(10.0, NOW + 86400),
        };
        record(&home, "main", both, NOW).unwrap();
        let only = Report {
            five_hour: w(50.0, NOW + 3000),
            seven_day: None,
        };
        record(&home, "dev", only, NOW + 600).unwrap();
        let s = load(&home).unwrap();
        assert_eq!((s.agent.as_str(), s.updated), ("dev", NOW + 600));
        assert_eq!(s.report.five_hour, w(50.0, NOW + 3000));
        assert_eq!(s.report.seven_day, w(10.0, NOW + 86400), "kept");
        // 不合法的不覆寫
        let bad = Report {
            five_hour: w(500.0, NOW + 60),
            seven_day: None,
        };
        assert!(record(&home, "x", bad, NOW).is_err());
        assert_eq!(load(&home).unwrap().agent, "dev");
    }
}

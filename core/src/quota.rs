//! Claude 訂閱的用量配額 (statusLine 的 `rate_limits`)：agent 容器的 `/opt/uran/hooks/statusline` 經 miranda
//! (`POST /hook/quota`) 回報，core 檢查後存最新一筆到 `state/quota.json`，WebUI 的狀態列顯示 (op `quota.get`)。
//! 另以 `state/quota-agents.json` 存每個 Agent 自己的最新一筆，給配額用完後續跑的時間 (別的 Agent 可能是別的帳號)。
//! agent 可以偽造或不送：只用於顯示與續跑的時間，不作為核准或權限的依據 (docs/tasks.md)。

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::home::Home;

pub const FILE: &str = "quota.json";
/// 每個 Agent 的最新一筆 (`{"<agent>": Stored}`)
pub const AGENTS_FILE: &str = "quota-agents.json";
/// [`AGENTS_FILE`] 最多留幾個 Agent (超過時去掉最久沒回報的)
const MAX_AGENTS: usize = 64;
/// 檔案大小上限 (讀到更大的當作沒有)
const MAX_FILE: usize = 4096;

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

impl Report {
    /// 只留通過檢查的區間 (一個區間不合理時，另一個仍可記錄)；都不合理時為 `None`
    pub fn valid_windows(self, now: u64) -> Option<Report> {
        let one = |five: Option<Window>, week: Option<Window>| {
            let r = Report {
                five_hour: five,
                seven_day: week,
            };
            r.check(now).is_ok().then_some(r)
        };
        let five = one(self.five_hour, None).and_then(|r| r.five_hour);
        let week = one(None, self.seven_day).and_then(|r| r.seven_day);
        (five.is_some() || week.is_some()).then_some(Report {
            five_hour: five,
            seven_day: week,
        })
    }
}

fn path(home: &Home) -> std::path::PathBuf {
    home.path(crate::home::STATE).join(FILE)
}

/// `report` 沒有的區間沿用 `prev` 的 (重置時間還沒過的)
fn merged(report: &Report, prev: Option<&Stored>, agent: &str, now: u64) -> Stored {
    let keep =
        |w: &Option<Window>, old: Option<&Window>| w.clone().or_else(|| old.filter(|o| o.resets_at >= now).cloned());
    Stored {
        agent: agent.to_string(),
        updated: now,
        report: Report {
            five_hour: keep(&report.five_hour, prev.and_then(|p| p.report.five_hour.as_ref())),
            seven_day: keep(&report.seven_day, prev.and_then(|p| p.report.seven_day.as_ref())),
        },
    }
}

/// 回報可能同時來自多個回合：[`AGENTS_FILE`] 的讀改寫要排隊
static RECORD: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 互動 session (statusLine) 的回報：只覆寫顯示用的最新一筆。互動 session 可能用 `/login` 的別的帳號
/// (`--remote` 一定是)，不寫進續跑時間依據的這個 Agent 的一筆
pub fn record_display(home: &Home, agent: &str, report: Report, now: u64) -> Result<()> {
    report.check(now)?;
    let _g = RECORD.lock().unwrap_or_else(|e| e.into_inner());
    write_latest(home, &report, agent, now)
}

fn write_latest(home: &Home, report: &Report, agent: &str, now: u64) -> Result<()> {
    let latest = merged(report, load(home).as_ref(), agent, now);
    let body = serde_json::to_vec(&latest).map_err(|e| Error::new(format!("quota: {e}")))?;
    crate::home::write_atomic(&path(home), &body)
}

/// headless 回合 (core 開的，帳號與續跑時相同) 的回報：檢查後覆寫最新一筆 (顯示用，沒有回報的區間沿用前一筆)，
/// 並更新這個 Agent 自己的一筆 (只沿用自己的)
pub fn record(home: &Home, agent: &str, report: Report, now: u64) -> Result<()> {
    report.check(now)?;
    let _g = RECORD.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = load_agents(home);
    let own = merged(&report, all.get(agent), agent, now);
    all.insert(agent.to_string(), own);
    // 區間都過了的去掉；太多時去掉最久沒回報的
    all.retain(|_, q| {
        [&q.report.five_hour, &q.report.seven_day]
            .into_iter()
            .flatten()
            .any(|w| w.resets_at >= now)
    });
    while all.len() > MAX_AGENTS {
        let Some(oldest) = all.iter().min_by_key(|(_, q)| q.updated).map(|(k, _)| k.clone()) else {
            break;
        };
        all.remove(&oldest);
    }
    let body = serde_json::to_vec(&all).map_err(|e| Error::new(format!("quota: {e}")))?;
    if body.len() <= MAX_FILE * MAX_AGENTS {
        crate::home::write_atomic(&agents_path(home), &body)?;
    }
    write_latest(home, &report, agent, now)
}

fn agents_path(home: &Home) -> std::path::PathBuf {
    home.path(crate::home::STATE).join(AGENTS_FILE)
}

fn load_agents(home: &Home) -> std::collections::BTreeMap<String, Stored> {
    std::fs::read(agents_path(home))
        .ok()
        .filter(|b| b.len() <= MAX_FILE * MAX_AGENTS)
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// headless 的 claude (`-p`，對話與 Auto) 不執行 statusLine：改由 stream-json 的
/// `{"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":0.42,"resetsAt":…},…}}}`
/// 取得 (Claude Code 2.1.341 實測；`utilization` 是 0..=1 的比例)。不是這種事件或沒有任何區間時為 `None`
pub fn from_stream(v: &serde_json::Value) -> Option<Report> {
    if v.get("type")?.as_str()? != "rate_limit_event" {
        return None;
    }
    let windows = v.pointer("/rate_limit_info/unifiedWindows")?;
    let w = |name: &str| {
        let x = windows.get(name)?;
        let used = x.get("utilization")?.as_f64()?;
        Some(Window {
            // 換算成百分比，取到小數兩位 (0.42 → 42，不留浮點誤差)
            used_percentage: (used * 10000.0).round() / 100.0,
            resets_at: x.get("resetsAt")?.as_u64()?,
        })
    };
    let r = Report {
        five_hour: w("five_hour"),
        seven_day: w("seven_day"),
    };
    (r.five_hour.is_some() || r.seven_day.is_some()).then_some(r)
}

use crate::tasks::quota_waits::Window as Limit;

/// stream-json 的 `rate_limit_event` 說這次請求被配額擋下：`status` 為 `rejected`、沒有改用 extra usage
/// (`isUsingOverage` 為 true 時請求會照常進行)。回傳區間與重置時間 (epoch 秒)。
/// `rateLimitType` 以 `five_hour` 開頭為 5 小時，其他 (`seven_day`、`seven_day_opus` 等) 為每週
pub fn rejected(v: &serde_json::Value) -> Option<(Limit, u64)> {
    if v.get("type")?.as_str()? != "rate_limit_event" {
        return None;
    }
    let info = v.get("rate_limit_info")?;
    if info.get("status")?.as_str()? != "rejected" || info.get("isUsingOverage").and_then(|o| o.as_bool()) == Some(true)
    {
        return None;
    }
    let window = if event_kind(v)?.starts_with("five_hour") {
        Limit::FiveHour
    } else {
        Limit::SevenDay
    };
    Some((window, info.get("resetsAt")?.as_u64()?))
}

/// `rate_limit_event` 的 `rateLimitType` (沒有時為空字串)；不是這個事件時為 `None`
pub fn event_kind(v: &serde_json::Value) -> Option<String> {
    if v.get("type")?.as_str()? != "rate_limit_event" {
        return None;
    }
    let kind = v.get("rate_limit_info")?.get("rateLimitType").and_then(|t| t.as_str());
    Some(kind.unwrap_or("").to_string())
}

/// `rateLimitType` 只限定某個模型 (`seven_day_opus`、`seven_day_sonnet` 等)：用完時 claude 可能改用別的模型繼續
pub fn model_specific(kind: &str) -> bool {
    !matches!(kind, "" | "five_hour" | "seven_day")
}

/// claude 回報的錯誤看起來是訂閱配額用完 (沒有收到 [`rejected`] 時的備援)：
/// `Claude AI usage limit reached`、`You've hit your limit`、`5-hour limit reached`、`Weekly limit reached` 等 (大小寫不拘)。
/// `Context limit reached` 這類別的上限不算
pub fn limit_message(text: &str) -> bool {
    let t = text.to_lowercase();
    // API key 的花費上限 (`You have reached your specified API usage limits`) 不是訂閱的配額：重置時間無關
    if t.contains("api usage limit") {
        return false;
    }
    t.contains("usage limit")
        || t.contains("hit your limit")
        || ["-hour limit reached", "weekly limit reached", "opus limit reached"]
            .iter()
            .any(|p| t.contains(p))
}

/// [`limit_message`] 時用：最新一筆配額中用完的區間 (使用率 99% 以上、還沒重置；兩個都是時取較晚重置的)
pub fn exhausted(s: &Stored, now: u64) -> Option<(Limit, u64)> {
    let full = |w: &Option<Window>, l: Limit| {
        w.as_ref()
            .filter(|w| w.used_percentage >= 99.0 && w.resets_at > now)
            .map(|w| (l, w.resets_at))
    };
    [
        full(&s.report.five_hour, Limit::FiveHour),
        full(&s.report.seven_day, Limit::SevenDay),
    ]
    .into_iter()
    .flatten()
    .max_by_key(|x| x.1)
}

/// 這個 Agent 自己回報的最新一筆 (續跑的判斷用；別的 Agent 可能是別的帳號)
pub fn load_for(home: &Home, agent: &str) -> Option<Stored> {
    load_agents(home).remove(agent).filter(|q| q.agent == agent)
}

/// 最新一筆；沒有、讀不到或格式不對時為 `None`
pub fn load(home: &Home) -> Option<Stored> {
    let bytes = std::fs::read(path(home)).ok()?;
    if bytes.len() > MAX_FILE {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 續跑只看自己回報的配額；別的 Agent (可能是別的帳號) 的區間不沿用到自己的紀錄
    #[test]
    fn quota_records_stay_with_their_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let now = 1_796_900_000;
        let w = |pct: f64, after: u64| {
            Some(Window {
                used_percentage: pct,
                resets_at: now + after,
            })
        };
        let full = Report {
            five_hour: w(100.0, 1800),
            seven_day: w(100.0, 86400),
        };
        record(&home, "b", full, now).unwrap();
        assert_eq!(load_for(&home, "b").unwrap().agent, "b");
        assert!(load_for(&home, "a").is_none() && load_for(&home, "B").is_none());
        let five_only = Report {
            five_hour: w(10.0, 1800),
            seven_day: None,
        };
        record(&home, "a", five_only.clone(), now).unwrap();
        let a = load_for(&home, "a").unwrap();
        assert!(a.report.seven_day.is_none(), "{:?}", a.report);
        assert_eq!(exhausted(&a, now), None);
        // 別的 Agent 之後回報：自己的一筆還在
        assert_eq!(load_for(&home, "b").unwrap().report.seven_day, w(100.0, 86400));
        assert_eq!(load(&home).unwrap().agent, "a");
        // 同一個 Agent 才沿用
        record(
            &home,
            "a",
            Report {
                five_hour: None,
                seven_day: w(50.0, 86400),
            },
            now,
        )
        .unwrap();
        assert_eq!(load_for(&home, "a").unwrap().report.five_hour, five_only.five_hour);
        // 互動 session 的回報只改顯示用的一筆
        record_display(&home, "a", full_again(now), now).unwrap();
        assert_eq!(load(&home).unwrap().report.five_hour.unwrap().used_percentage, 100.0);
        assert_eq!(load_for(&home, "a").unwrap().report.five_hour, five_only.five_hour);
        assert!(record_display(&home, "a", bad(now), now).is_err());
    }

    fn full_again(now: u64) -> Report {
        Report {
            five_hour: Some(Window {
                used_percentage: 100.0,
                resets_at: now + 1800,
            }),
            seven_day: None,
        }
    }

    fn bad(now: u64) -> Report {
        Report {
            five_hour: Some(Window {
                used_percentage: 142.0,
                resets_at: now + 1800,
            }),
            seven_day: None,
        }
    }

    #[test]
    fn rejected_events_name_the_window_and_reset() {
        let ev = |status: &str, kind: &str, overage: bool| {
            serde_json::json!({"type":"rate_limit_event","rate_limit_info":{"status":status,"resetsAt":1_796_924_050u64,
                "rateLimitType":kind,"isUsingOverage":overage}})
        };
        assert_eq!(
            rejected(&ev("rejected", "five_hour", false)),
            Some((Limit::FiveHour, 1_796_924_050))
        );
        assert_eq!(
            rejected(&ev("rejected", "seven_day_opus", false)),
            Some((Limit::SevenDay, 1_796_924_050))
        );
        assert_eq!(
            rejected(&ev("rejected", "", false)),
            Some((Limit::SevenDay, 1_796_924_050))
        );
        // extra usage 接手、只是警告、允許：不是中斷
        assert_eq!(rejected(&ev("rejected", "five_hour", true)), None);
        assert_eq!(rejected(&ev("allowed_warning", "five_hour", false)), None);
        assert_eq!(rejected(&ev("allowed", "five_hour", false)), None);
        // 大小寫、其他事件類型、巢在別的事件裡、重置時間不是正整數
        assert_eq!(rejected(&ev("Rejected", "five_hour", false)), None);
        let mut other = ev("rejected", "five_hour", false);
        other["type"] = "assistant".into();
        assert_eq!(rejected(&other), None);
        let nested = serde_json::json!({"type":"user","message":{"content":[{"type":"tool_result",
            "content": ev("rejected", "five_hour", false).to_string()}]}});
        assert_eq!(rejected(&nested), None);
        let mut neg = ev("rejected", "five_hour", false);
        neg["rate_limit_info"]["resetsAt"] = (-5).into();
        assert_eq!(rejected(&neg), None);
    }

    #[test]
    fn limit_messages_and_exhausted_windows() {
        assert!(limit_message("Claude AI usage limit reached|1796924050"));
        assert!(limit_message("You've hit your limit · resets 3pm (Asia/Taipei)"));
        assert!(limit_message("5-hour limit reached ∙ resets 3pm"));
        assert!(!limit_message("Invalid API key"));
        assert!(!limit_message("API Error: 529 overloaded"));
        assert!(limit_message("Weekly limit reached ∙ resets Mon 9am"));
        assert!(!limit_message("Context limit reached · /compact or /clear to continue"));
        assert!(!limit_message("Rate limit reached for requests"));
        assert!(!limit_message(
            "API Error: 400 You have reached your specified API usage limits. You will regain access on 2027-01-01"
        ));
        assert!(!limit_message("you have reached your specified api usage limits"));
        let s = |five: f64, week: f64| Stored {
            agent: "a".into(),
            updated: 0,
            report: Report {
                five_hour: Some(Window {
                    used_percentage: five,
                    resets_at: 2_000,
                }),
                seven_day: Some(Window {
                    used_percentage: week,
                    resets_at: 9_000,
                }),
            },
        };
        assert_eq!(exhausted(&s(100.0, 40.0), 1_000), Some((Limit::FiveHour, 2_000)));
        assert_eq!(exhausted(&s(100.0, 99.0), 1_000), Some((Limit::SevenDay, 9_000)));
        assert_eq!(exhausted(&s(98.9, 10.0), 1_000), None);
        // 已經重置的不算
        assert_eq!(exhausted(&s(100.0, 10.0), 2_000), None);
    }

    const NOW: u64 = 1_796_600_000;

    fn w(p: f64, r: u64) -> Option<Window> {
        Some(Window {
            used_percentage: p,
            resets_at: r,
        })
    }

    /// Claude Code 2.1.341 的 `rate_limit_event` (以假的 API 回應 header 實測取得的那一行)
    #[test]
    fn stream_rate_limit_events_become_reports() {
        let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1796924050,"rateLimitType":"five_hour","isUsingOverage":false,"unifiedWindows":{"five_hour":{"utilization":0.42,"resetsAt":1796924050,"status":"allowed"},"seven_day":{"utilization":0.13,"resetsAt":1797179650,"status":"allowed"}}},"uuid":"u","session_id":"s"}"#;
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(
            from_stream(&v),
            Some(Report {
                five_hour: w(42.0, 1_796_924_050),
                seven_day: w(13.0, 1_797_179_650),
            })
        );
        // 只有一個區間；utilization 0.075 → 7.5
        let one = serde_json::json!({"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"seven_day":{"utilization":0.075,"resetsAt":5}}}});
        assert_eq!(
            from_stream(&one),
            Some(Report {
                five_hour: None,
                seven_day: w(7.5, 5)
            })
        );
        // 其他型別、沒有區間、欄位型別不對：不是配額
        for bad in [
            serde_json::json!({"type":"assistant","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":0.1,"resetsAt":5}}}}),
            serde_json::json!({"type":"rate_limit_event","rate_limit_info":{"status":"allowed"}}),
            serde_json::json!({"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":"0.1","resetsAt":5}}}}),
            serde_json::json!({"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":0.1,"resetsAt":-5}}}}),
        ] {
            assert_eq!(from_stream(&bad), None, "{bad}");
        }
        // 超出範圍的區間 (例：用量超過 100%) 去掉，另一個照樣保留
        let over = serde_json::json!({"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{
            "five_hour":{"utilization":1.5,"resetsAt":NOW + 60},"seven_day":{"utilization":0.6,"resetsAt":NOW + 86400}}}});
        let r = from_stream(&over).unwrap();
        assert!(r.clone().check(NOW).is_err());
        assert_eq!(
            r.valid_windows(NOW),
            Some(Report {
                five_hour: None,
                seven_day: w(60.0, NOW + 86400)
            })
        );
        let none = Report {
            five_hour: w(101.0, NOW + 60),
            seven_day: None,
        };
        assert_eq!(none.valid_windows(NOW), None);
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

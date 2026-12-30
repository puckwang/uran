//! 排程 (`docs/web/schedules.md`)：cron 運算式，`schedules.*` 的參數與結果。

use serde::{Deserialize, Deserializer, Serialize};

use crate::agents::{Document, Name};
use crate::text::{Invalid, TaskTitle};
use crate::wire::Id;

/// 排程文字的上限 (bytes)
pub const MAX_TEXT: usize = 8 * 1024;
/// cron 運算式的上限 (bytes)
pub const MAX_CRON: usize = 120;

const DAY: i64 = 1440;
/// 往後找下一次的天數：2 月 29 日最久隔 8 年 (跨過不是閏年的整百年)
const HORIZON_DAYS: i64 = 366 * 8 + 1;

/// 5 欄 cron：分、時、日、月、星期。每欄可用 `*`、數字、範圍 `a-b`、步進 `*/n`、`a-b/n`、逗號清單；
/// 星期 0 與 7 都是星期日。不接受名稱 (`MON`)、`@daily`、`L`、`W`、`?`。
/// 日與星期都有限制時，符合其中一個就算 (vixie-cron)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    text: String,
    minute: u64,
    hour: u64,
    day: u64,
    month: u64,
    week: u64,
    /// 日、星期欄以 `*` 開頭 (沒有限制)
    any_day: bool,
    any_week: bool,
}

fn bad(reason: &'static str) -> Invalid {
    Invalid { field: "cron", reason }
}

fn number(s: &str) -> Option<u32> {
    (!s.is_empty() && s.len() <= 2 && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

/// 一欄 → 位元遮罩
fn field(s: &str, lo: u32, hi: u32) -> Option<u64> {
    let mut mask = 0u64;
    for part in s.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, n)) => (r, Some(number(n).filter(|n| *n > 0)?)),
            None => (part, None),
        };
        let (a, b) = if range == "*" {
            (lo, hi)
        } else if let Some((a, b)) = range.split_once('-') {
            (number(a)?, number(b)?)
        } else {
            // 步進只能接在 `*` 或範圍後面
            let n = number(range).filter(|_| step.is_none())?;
            (n, n)
        };
        if a < lo || b > hi || a > b {
            return None;
        }
        let mut v = a;
        while v <= b {
            mask |= 1 << v;
            v += step.unwrap_or(1);
        }
    }
    Some(mask)
}

impl Cron {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        const FORMAT: &str = "must be 5 fields: minute hour day month weekday (numbers, *, a-b, */n, lists)";
        if s.len() > MAX_CRON || !s.bytes().all(|b| b.is_ascii_graphic() || b == b' ') {
            return Err(bad(FORMAT));
        }
        let f: Vec<&str> = s.split(' ').filter(|x| !x.is_empty()).collect();
        let [mi, ho, da, mo, we] = f[..] else {
            return Err(bad(FORMAT));
        };
        let get = |s: &str, lo, hi| field(s, lo, hi).ok_or(bad(FORMAT));
        let week = get(we, 0, 7)?;
        let c = Cron {
            text: f.join(" "),
            minute: get(mi, 0, 59)?,
            hour: get(ho, 0, 23)?,
            day: get(da, 1, 31)?,
            month: get(mo, 1, 12)?,
            // 7 也是星期日
            week: (week | (week >> 7)) & 0x7f,
            any_day: da.starts_with('*'),
            any_week: we.starts_with('*'),
        };
        // 例如 2 月 30 日：永遠不會到
        if c.next(0).is_none() {
            return Err(bad("never matches a date"));
        }
        Ok(c)
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    fn on_day(&self, days: i64) -> bool {
        let (_, m, d) = civil(days);
        // 1970-01-01 是星期四
        let w = (days + 4).rem_euclid(7);
        let day = self.day >> d & 1 == 1;
        let week = self.week >> w & 1 == 1;
        self.month >> m & 1 == 1
            && if self.any_day || self.any_week {
                day && week
            } else {
                day || week
            }
    }

    /// `after` 之後 (不含) 第一個符合的時間。單位是當地時間 1970-01-01 00:00 起的分鐘
    pub fn next(&self, after: i64) -> Option<i64> {
        let from = after + 1;
        let first = from.div_euclid(DAY);
        for days in first..first + HORIZON_DAYS {
            if !self.on_day(days) {
                continue;
            }
            let start = if days == first { from.rem_euclid(DAY) } else { 0 };
            let hit = (start..DAY).find(|t| self.hour >> (t / 60) & 1 == 1 && self.minute >> (t % 60) & 1 == 1);
            if let Some(t) = hit {
                return Some(days * DAY + t);
            }
        }
        None
    }

    /// 從 `after` 起接下來 100 次之中最短的間隔 (分鐘)
    pub fn min_gap(&self, after: i64) -> i64 {
        let (mut at, mut gap) = (self.next(after), i64::MAX);
        for _ in 0..100 {
            let next = at.and_then(|t| self.next(t));
            let (Some(a), Some(b)) = (at, next) else { break };
            gap = gap.min(b - a);
            at = next;
        }
        gap
    }
}

/// 1970-01-01 起的天數 → (年, 月, 日)：Howard Hinnant 的 civil_from_days
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

impl Serialize for Cron {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.text)
    }
}

impl<'de> Deserialize<'de> for Cron {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Cron::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// 排程要 Agent 做的事：1..=8 KiB，可換行，不全是空白
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ScheduleText(Document<MAX_TEXT>);

impl ScheduleText {
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl<'de> Deserialize<'de> for ScheduleText {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let doc = Document::deserialize(d)?;
        if doc.as_str().trim().is_empty() {
            return Err(serde::de::Error::custom("empty"));
        }
        Ok(Self(doc))
    }
}

/// `schedules.save`：新增 (沒有 `id`) 或修改定期排程
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ScheduleSave {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Id>,
    pub agent: Name,
    pub title: TaskTitle,
    pub text: ScheduleText,
    pub cron: Cron,
    /// 接續上一次的對話 (預設每次開新對話)
    pub same_chat: bool,
    /// 錯過時補跑一次
    pub catch_up: bool,
}

/// `schedules.act` 的動作：`resume` 也用來啟用 Agent 提出的；`run` 立即執行；`remove` 刪除 (稍後喚醒為取消)
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ScheduleDo {
    Pause,
    Resume,
    Run,
    Remove,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ScheduleAct {
    pub id: Id,
    pub action: ScheduleDo,
}

/// 一個排程
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ScheduleView {
    pub id: u64,
    /// `recurring` (定期排程)、`wake` (稍後喚醒)、`watch` (盯 MR)
    pub kind: String,
    /// 盯 MR 的對象：`reviewer <名稱>`，或以逗號分隔的 `group/project!iid`
    pub on: Option<String>,
    /// 盯的 MR 的 pipeline 結束時也喚醒：`failed`、`success`、`all`；不喚醒時沒有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipelines: Option<String>,
    pub agent: String,
    /// 稍後喚醒、盯 MR 的對話
    pub chat: Option<String>,
    pub title: String,
    pub text: String,
    pub cron: Option<String>,
    /// `active`、`proposed` (Agent 提出，等你啟用)、`paused`
    pub state: String,
    pub same_chat: bool,
    pub catch_up: bool,
    /// Agent 建立的 (否則是你)
    pub by_agent: bool,
    pub created_ms: i64,
    /// 下一次的時間；暫停、等你啟用、主機時區讀不到時沒有
    pub next_ms: Option<i64>,
    /// 上一次到時間的時刻與結果：`started`、`missed`、`skipped`、`failed`
    pub last_ms: Option<i64>,
    pub last_result: Option<String>,
    /// 結果或暫停的原因
    pub note: Option<String>,
    /// 上一次執行的對話與它目前的狀態；上一次沒有開始 (`missed`、`skipped`、開始不了的 `failed`) 時沒有
    pub last_chat: Option<String>,
    pub last_chat_state: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 當地時間 → 分鐘 (天數以 `date -u -d <日期> +%s` 除以 86400 算出)
    fn at(days: i64, h: i64, m: i64) -> i64 {
        days * DAY + h * 60 + m
    }
    /// 2026-12-22 (星期二)
    const TUE: i64 = 20_809;

    #[test]
    fn civil_dates_known_values() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(TUE), (2026, 12, 22));
        assert_eq!(civil(21_243), (2028, 2, 29));
        assert_eq!(civil(-1), (1969, 12, 31));
    }

    #[test]
    fn next_time_exact_values() {
        let next = |c: &str, t| Cron::parse(c).unwrap().next(t).unwrap();
        // 每天 09:00：之前、剛好、之後
        assert_eq!(next("0 9 * * *", at(TUE, 8, 59)), at(TUE, 9, 0));
        assert_eq!(next("0 9 * * *", at(TUE, 9, 0)), at(TUE + 1, 9, 0));
        // 平日：星期五 09:00 之後是星期一
        assert_eq!(next("0 9 * * 1-5", at(TUE + 3, 9, 0)), at(TUE + 6, 9, 0));
        // 星期日寫成 0 或 7
        for c in ["30 7 * * 0", "30 7 * * 7", "30 7 * * 7,0"] {
            assert_eq!(next(c, at(TUE, 0, 0)), at(TUE + 5, 7, 30), "{c}");
        }
        // 步進與清單
        assert_eq!(next("*/20 * * * *", at(TUE, 23, 40)), at(TUE + 1, 0, 0));
        assert_eq!(next("5-59/25 8,20 * * *", at(TUE, 8, 30)), at(TUE, 8, 55));
        assert_eq!(next("5-59/25 8,20 * * *", at(TUE, 8, 55)), at(TUE, 20, 5));
        // 每月 31 日：跳過沒有 31 日的月份 (2026-12-31 → 2027-01-31 → 2027-03-31)
        let c = Cron::parse("0 0 31 * *").unwrap();
        let a = c.next(at(TUE, 0, 0)).unwrap();
        assert_eq!(a, at(TUE + 9, 0, 0));
        let b = c.next(a).unwrap();
        assert_eq!((b - a) / DAY, 31);
        assert_eq!((c.next(b).unwrap() - b) / DAY, 59);
        // 閏日：2028-02-29
        assert_eq!(next("0 12 29 2 *", at(TUE, 0, 0)), at(21_243, 12, 0));
        // 日與星期都限制：符合一個就算 (25 日或星期三 23 日)
        assert_eq!(next("0 0 25 * 3", at(TUE, 0, 0)), at(TUE + 1, 0, 0));
        assert_eq!(next("0 0 25 * 3", at(TUE + 1, 0, 0)), at(TUE + 3, 0, 0));
        // 有一欄以 * 開頭：兩個都要符合
        assert_eq!(next("0 0 */31 * 5", at(TUE, 0, 0)), at(TUE + 10, 0, 0));
    }

    #[test]
    fn min_gap_finds_the_shortest() {
        let gap = |c: &str| Cron::parse(c).unwrap().min_gap(at(TUE, 0, 0));
        assert_eq!(gap("*/15 * * * *"), 15);
        assert_eq!(gap("0,1 9 * * *"), 1);
        assert_eq!(gap("0 9 * * *"), 1440);
        // 23:50 與隔天 00:00
        assert_eq!(gap("0,50 0,23 * * *"), 10);
    }

    #[test]
    fn malformed_cron_is_rejected() {
        for c in [
            "",
            "* * * *",
            "* * * * * *",
            "60 * * * *",
            "* 24 * * *",
            "* * 0 * *",
            "* * 32 * *",
            "* * * 13 *",
            "* * * * 8",
            "*/0 * * * *",
            "5/10 * * * *",
            "5-1 * * * *",
            "-1 * * * *",
            "+1 * * * *",
            "1,,2 * * * *",
            "0 9 * * MON",
            "@daily",
            "0 9 * * ?",
            "0\t9 * * *",
            "0 9 * * *\n",
            "０ 9 * * *",
            "001 9 * * *",
            // 永遠不會到
            "0 0 30 2 *",
            "0 0 31 4,6 *",
        ] {
            assert!(Cron::parse(c).is_err(), "{c:?}");
        }
        assert!(Cron::parse(&format!("{} * * * *", vec!["1"; 80].join(","))).is_err());
        assert_eq!(Cron::parse(" 0  9 * * * ").unwrap().as_str(), "0 9 * * *");
    }

    #[test]
    fn save_is_strict() {
        let ok =
            r#"{"agent":"main","title":"晨間","text":"a\nb","cron":"0 9 * * *","same_chat":false,"catch_up":true}"#;
        assert!(serde_json::from_str::<ScheduleSave>(ok).is_ok());
        for (from, to) in [
            (r#""cron":"0 9 * * *""#, r#""cron":"0 9 * *""#),
            (r#""text":"a\nb""#, r#""text":"  ""#),
            (r#""text":"a\nb""#, r#""text":"a\u202eb""#),
            (r#""title":"晨間""#, r#""title":"a\nb""#),
            (r#""agent":"main""#, r#""agent":"../main""#),
            (r#""same_chat":false"#, r#""same_chat":0"#),
            (r#""catch_up":true"#, r#""catch_up":true,"by_agent":true"#),
            (r#""catch_up":true"#, r#""catch_up":true,"id":0"#),
        ] {
            assert!(
                serde_json::from_str::<ScheduleSave>(&ok.replace(from, to)).is_err(),
                "{to}"
            );
        }
        assert!(serde_json::from_str::<ScheduleAct>(r#"{"id":1,"action":"run"}"#).is_ok());
        assert!(serde_json::from_str::<ScheduleAct>(r#"{"id":1,"action":"enable"}"#).is_err());
    }
}

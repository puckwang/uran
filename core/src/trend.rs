//! 系統用量的取樣 (WebUI 總覽的系統趨勢)：WebUI 啟用時 daemon 每分鐘把 CPU、RAM、Swap、磁碟的千分比
//! 寫到 `state/trend/YYYY-MM-DD.jsonl` (一行一筆)，保留 8 天；`dashboard.get` 依時間範圍分格取平均。
//! 只有數字，沒有 agent 寫的內容。

use std::io::Write as _;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uran_web_proto::admin::SystemView;
use uran_web_proto::dashboard::SystemPoint;

use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::time;

pub const DIR: &str = "trend";
/// 保存天數 (總覽最長看 7 天)
const KEEP_DAYS: i64 = 8;
/// 一個日檔最多讀取的大小 (每分鐘一筆約 60 bytes，一天約 90 KB)
const MAX_FILE: u64 = 1024 * 1024;

/// 一次取樣：時間 (epoch 毫秒) 與千分比 (0–1000；讀不到的為 `None`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub t: i64,
    pub cpu: Option<u16>,
    pub ram: Option<u16>,
    pub swap: Option<u16>,
    pub disk: Option<u16>,
}

fn dir(home: &Home) -> PathBuf {
    home.path(home::STATE).join(DIR)
}

/// `part / whole` 的千分比 (上限 1000)；`whole` 為 0 或缺任一個時為 `None`
fn permille(part: Option<u64>, whole: Option<u64>) -> Option<u16> {
    match (part, whole) {
        (Some(p), Some(w)) if w > 0 => Some(((p as u128 * 1000 / w as u128).min(1000)) as u16),
        _ => None,
    }
}

impl Sample {
    /// 由 `system.stats` 的結果計算，與總覽的長條相同：CPU 為整台的用量 (讀不到時為執行中容器的合計；
    /// 取兩者較大的) 占全部 CPU 的比例，RAM 為 MemTotal − MemAvailable (同上) 占 MemTotal 的比例
    pub fn from_system(v: &SystemView, now: i64) -> Self {
        let running = || v.containers.iter().filter(|c| c.state == "running");
        let host_mem = v.mem_total.zip(v.mem_available).map(|(t, a)| t.saturating_sub(a));
        let cpu_x10: u64 = running()
            .filter_map(|c| c.cpu_x10)
            .sum::<u64>()
            .max(v.host_cpu_x10.unwrap_or(0));
        let mem: u64 = running()
            .filter_map(|c| c.mem_used)
            .sum::<u64>()
            .max(host_mem.unwrap_or(0));
        let any = running().next().is_some() || v.host_cpu_x10.is_some() || host_mem.is_some();
        Self {
            t: now,
            // CPU% × 10 的合計 / CPU 數 = 占全部 CPU 的千分比
            cpu: v
                .cpus
                .filter(|n| *n > 0 && any)
                .map(|n| (cpu_x10 / u64::from(n)).min(1000) as u16),
            ram: permille(any.then_some(mem), v.mem_total),
            swap: permille(v.swap_used, v.swap_total),
            disk: permille(v.disk_used, v.disk_total),
        }
    }

    fn valid(&self) -> bool {
        [self.cpu, self.ram, self.swap, self.disk]
            .iter()
            .all(|v| v.is_none_or(|n| n <= 1000))
    }
}

/// 加一筆到當天的日檔，並刪除超過保存期限的日檔
pub fn record(home: &Home, s: &Sample) -> Result<()> {
    let d = dir(home);
    home::ensure_private_dir(&d)?;
    let path = d.join(format!("{}.jsonl", time::date(s.t)));
    let line = serde_json::to_string(s).map_err(|e| Error::new(format!("trend: {e}")))?;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| writeln!(f, "{line}"))
        .map_err(|e| Error::io(path.display(), e))?;
    let cutoff = format!("{}.jsonl", time::date(s.t - KEEP_DAYS * time::DAY_MS));
    for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        // 只刪自己的日檔 (YYYY-MM-DD.jsonl)，且不跟隨 symlink
        let ours = name.len() == cutoff.len()
            && name.ends_with(".jsonl")
            && name.bytes().take(10).all(|b| b.is_ascii_digit() || b == b'-');
        if ours && name < cutoff.as_str() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

/// `[from, from + n × bucket]` 的取樣分成 `n` 格，各格取平均 (沒有取樣的格為 `None`)。
/// 讀不到、格式不對的行略過 (趨勢只是參考)
pub fn load(home: &Home, from: i64, bucket: i64, n: usize) -> Vec<Option<SystemPoint>> {
    let mut sum = vec![[(0u64, 0u32); 4]; n];
    if bucket <= 0 || n == 0 {
        return vec![None; n];
    }
    let to = from + bucket * n as i64;
    let d = dir(home);
    let mut day = from - from.rem_euclid(time::DAY_MS);
    while day <= to {
        let path = d.join(format!("{}.jsonl", time::date(day)));
        day += time::DAY_MS;
        // 一般檔案才讀 (不跟隨 symlink)，並限制大小
        if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file() && m.len() <= MAX_FILE) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for s in text
            .lines()
            .filter_map(|l| serde_json::from_str::<Sample>(l).ok())
            .filter(Sample::valid)
        {
            if s.t < from || s.t > to {
                continue;
            }
            let i = (((s.t - from) / bucket) as usize).min(n - 1);
            for (k, v) in [s.cpu, s.ram, s.swap, s.disk].into_iter().enumerate() {
                if let Some(v) = v {
                    sum[i][k].0 += u64::from(v);
                    sum[i][k].1 += 1;
                }
            }
        }
    }
    sum.into_iter()
        .map(|b| {
            let avg = |k: usize| (b[k].1 > 0).then(|| (b[k].0 / u64::from(b[k].1)) as u16);
            b.iter().any(|x| x.1 > 0).then(|| SystemPoint {
                cpu: avg(0),
                ram: avg(1),
                swap: avg(2),
                disk: avg(3),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use uran_web_proto::admin::ContainerStat;

    fn home() -> (tempfile::TempDir, Home) {
        let t = tempfile::tempdir().unwrap();
        let h = Home::open_at(&t.path().join("u")).unwrap();
        (t, h)
    }

    fn container(state: &str, cpu_x10: u64, mem: u64) -> ContainerStat {
        ContainerStat {
            name: "agent".into(),
            state: state.into(),
            cpu_x10: Some(cpu_x10),
            mem_used: Some(mem),
            mem_limit: None,
            swap_used: None,
            swap_total: None,
            net_rx: None,
            net_tx: None,
            pids: None,
            ports: String::new(),
        }
    }

    /// 千分比與總覽的算法相同：4 核、兩個執行中容器各 CPU 96.0% → (960 + 960) / 4 = 480‰；
    /// RAM (6 + 2) GiB / 16 GiB = 500‰；Swap 512 MiB / 2 GiB = 250‰；磁碟 365 / 500 = 730‰。
    /// 停止的容器不算；缺資料為 None；超過 100% 以 1000 為上限
    #[test]
    fn samples_use_exact_permille() {
        const GIB: u64 = 1 << 30;
        let v = SystemView {
            containers: vec![
                container("running", 960, 6 * GIB),
                container("running", 960, 2 * GIB),
                container("exited", 4000, 64 * GIB),
            ],
            cpus: Some(4),
            mem_total: Some(16 * GIB),
            swap_total: Some(2 * GIB),
            swap_used: Some(GIB / 2),
            disk_total: Some(500 * GIB),
            disk_used: Some(365 * GIB),
            ws_disk_total: None,
            ws_disk_used: None,
            mem_available: None,
            host_cpu_x10: None,
            outdated: Vec::new(),
        };
        assert_eq!(
            Sample::from_system(&v, 7),
            Sample {
                t: 7,
                cpu: Some(480),
                ram: Some(500),
                swap: Some(250),
                disk: Some(730)
            }
        );
        let none = SystemView {
            containers: Vec::new(),
            cpus: None,
            mem_total: None,
            swap_total: Some(0),
            swap_used: Some(0),
            disk_total: None,
            disk_used: None,
            ws_disk_total: None,
            ws_disk_used: None,
            mem_available: None,
            host_cpu_x10: None,
            outdated: Vec::new(),
        };
        assert_eq!(
            Sample::from_system(&none, 1),
            Sample {
                t: 1,
                cpu: None,
                ram: None,
                swap: None,
                disk: None
            }
        );
        let over = SystemView {
            containers: vec![container("running", 9000, 64 * GIB)],
            cpus: Some(2),
            mem_total: Some(16 * GIB),
            ..none
        };
        let s = Sample::from_system(&over, 1);
        assert_eq!((s.cpu, s.ram), (Some(1000), Some(1000)));
        // 整台的用量 (含容器以外)：CPU 2400 / 4 核 = 600‰；RAM (16 − 4) / 16 = 750‰
        let host = SystemView {
            host_cpu_x10: Some(2400),
            mem_available: Some(4 * GIB),
            ..v.clone()
        };
        let s = Sample::from_system(&host, 1);
        assert_eq!((s.cpu, s.ram), (Some(600), Some(750)));
    }

    /// 分格取平均：每格 60 秒、3 格；格內 (100 + 300) / 2 = 200；沒有取樣的格為 None；
    /// 範圍外、壞掉的行、超過 1000 的值不算；右端 (now) 算在最後一格
    #[test]
    fn samples_are_averaged_per_bucket() {
        let (_t, h) = home();
        // 2026-12-07T00:10:00Z
        let from: i64 = 1_796_602_200_000;
        let s = |t: i64, v: u16| Sample {
            t,
            cpu: Some(v),
            ram: Some(v + 1),
            swap: None,
            disk: Some(730),
        };
        for x in [
            s(from - 1, 999),
            s(from, 100),
            s(from + 59_999, 300),
            s(from + 120_000, 500),
            s(from + 180_000, 700),
            s(from + 180_001, 999),
        ] {
            record(&h, &x).unwrap();
        }
        let day = dir(&h).join(format!("{}.jsonl", time::date(from)));
        let mut text = std::fs::read_to_string(&day).unwrap();
        text.push_str("not json\n");
        text.push_str(&format!(
            "{{\"t\":{},\"cpu\":5000,\"ram\":1,\"swap\":null,\"disk\":1}}\n",
            from + 1
        ));
        text.push_str(&format!(
            "{{\"t\":{},\"cpu\":1,\"ram\":1,\"swap\":null,\"disk\":1,\"x\":1}}\n",
            from + 1
        ));
        std::fs::write(&day, text).unwrap();
        let got = load(&h, from, 60_000, 3);
        assert_eq!(
            got,
            vec![
                Some(SystemPoint {
                    cpu: Some(200),
                    ram: Some(201),
                    swap: None,
                    disk: Some(730)
                }),
                None,
                Some(SystemPoint {
                    cpu: Some(600),
                    ram: Some(601),
                    swap: None,
                    disk: Some(730)
                }),
            ]
        );
        assert_eq!(load(&h, from, 0, 3), vec![None, None, None]);
        assert!(load(&h, from, 60_000, 0).is_empty());
    }

    /// 保留 8 天：更舊的日檔刪除；不是自己的檔案不動；日檔是 symlink 時不讀
    #[test]
    fn old_days_are_pruned_and_symlinks_are_not_read() {
        let (t, h) = home();
        let now: i64 = 1_796_602_200_000;
        let s = |t: i64| Sample {
            t,
            cpu: Some(1),
            ram: None,
            swap: None,
            disk: None,
        };
        record(&h, &s(now - 9 * time::DAY_MS)).unwrap();
        record(&h, &s(now - 7 * time::DAY_MS)).unwrap();
        std::fs::write(dir(&h).join("notes.txt"), "keep").unwrap();
        record(&h, &s(now)).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(dir(&h))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                format!("{}.jsonl", time::date(now - 7 * time::DAY_MS)),
                format!("{}.jsonl", time::date(now)),
                "notes.txt".to_string()
            ]
        );
        #[cfg(unix)]
        {
            let secret = t.path().join("secret.jsonl");
            std::fs::write(
                &secret,
                format!("{{\"t\":{now},\"cpu\":777,\"ram\":null,\"swap\":null,\"disk\":null}}\n"),
            )
            .unwrap();
            let day = dir(&h).join(format!("{}.jsonl", time::date(now)));
            std::fs::remove_file(&day).unwrap();
            std::os::unix::fs::symlink(&secret, &day).unwrap();
            assert_eq!(load(&h, now - 60_000, 60_000, 2), vec![None, None]);
        }
        let _ = t;
    }
}

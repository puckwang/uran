//! WebUI 的系統資源、agent 程序與 log (docs/web/screens.md「系統」)。
//!
//! 容器指令一律以固定參數組成 (使用者輸入不進入指令)；容器內 (agent 可控制) 的輸出一律視為不可信：
//! 嚴格解析、遮蔽秘密、清除控制字元、截斷。結果快取 [`CACHE_TTL`]，頁面輪詢不會每次都執行容器指令。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use uran_web_proto::admin::{
    AgentUsage, ContainerStat, LogEntry, LogSource, LogView, ProcView, SystemView, UsageView, agent_name_ok,
};

use super::web::Masker;
use super::{Context, agent};
use crate::process;

/// 結果沿用的時間
const CACHE_TTL: Duration = Duration::from_secs(5);
/// 每個容器指令的時間上限 (titania 等待 core 15 秒：系統頁最多 ps 一段 + stats 與 meminfo 平行一段)
const STEP: Duration = Duration::from_secs(6);
/// `ps` 的時間上限 (之後的 stats 依 ps 的結果)
const PS_STEP: Duration = Duration::from_secs(4);
/// 容器內執行指令時的 PATH：agent image 的 PATH 含 agent 可寫的目錄 (`~/.npm-global/bin`、`~/.local/bin`)，
/// 不能讓 agent 放一個假的 `tr`、`grep` 取代清洗或偽造輸出
pub const SAFE_PATH: &str = "PATH=/usr/bin:/bin";
/// 每個 agent 列出的程序上限
const MAX_PROCS: usize = 50;
/// 程序指令列的上限 (字元)
const MAX_COMMAND: usize = 200;
/// log 每行的上限 (字元)
const MAX_LOG_LINE: usize = 500;
/// 讀 auto.log、daemon.log 的位元組上限 (取最後的部分)
const MAX_LOG_FILE: u64 = 2 * 1024 * 1024;

fn cached<T: Clone>(slot: &Mutex<Option<(Instant, T)>>, make: impl FnOnce() -> T) -> T {
    let mut g = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, v)) = g.as_ref()
        && at.elapsed() < CACHE_TTL
    {
        return v.clone();
    }
    let v = make();
    *g = Some((Instant::now(), v.clone()));
    v
}

// ---------------------------------------------------------------- 解析 (純函式)

/// `12.34%` → CPU% × 10 (四捨五入)；`--` 等為 `None`
pub fn parse_percent(s: &str) -> Option<u64> {
    let v: f64 = s.trim().strip_suffix('%')?.trim().parse().ok()?;
    (0.0..1e7).contains(&v).then(|| (v * 10.0).round() as u64)
}

/// `1.5GiB`、`512kB`、`0B` → bytes (二進位與十進位單位都接受)
pub fn parse_bytes(s: &str) -> Option<u64> {
    let s = s.trim();
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (num, unit) = s.split_at(split);
    let v: f64 = num.parse().ok()?;
    let k: f64 = match unit.trim() {
        "B" => 1.0,
        "kB" | "KB" => 1e3,
        "KiB" => 1024.0,
        "MB" => 1e6,
        "MiB" => 1_048_576.0,
        "GB" => 1e9,
        "GiB" => 1_073_741_824.0,
        "TB" => 1e12,
        "TiB" => 1_099_511_627_776.0,
        _ => return None,
    };
    let b = v * k;
    (0.0..1e18).contains(&b).then(|| b.round() as u64)
}

/// `a / b` → (a, b)
pub fn parse_pair(s: &str) -> (Option<u64>, Option<u64>) {
    match s.split_once('/') {
        Some((a, b)) => (parse_bytes(a), parse_bytes(b)),
        None => (None, None),
    }
}

/// `/proc/meminfo` → (MemTotal, SwapTotal, SwapTotal − SwapFree)，bytes
pub fn parse_meminfo(text: &str) -> (Option<u64>, Option<u64>, Option<u64>) {
    let get = |key: &str| {
        text.lines().find_map(|l| {
            let rest = l.strip_prefix(key)?.strip_prefix(':')?;
            let kb: u64 = rest.trim().strip_suffix("kB")?.trim().parse().ok()?;
            kb.checked_mul(1024)
        })
    };
    let (total, swap, free) = (get("MemTotal"), get("SwapTotal"), get("SwapFree"));
    (total, swap, swap.zip(free).map(|(t, f)| t.saturating_sub(f)))
}

/// `/proc/meminfo` 的 MemAvailable (bytes)：MemTotal − MemAvailable 為整台 (容器引擎的 VM 或主機) 已用的 RAM
pub fn parse_mem_available(text: &str) -> Option<u64> {
    text.lines().find_map(|l| {
        let rest = l.strip_prefix("MemAvailable:")?;
        rest.trim()
            .strip_suffix("kB")?
            .trim()
            .parse::<u64>()
            .ok()?
            .checked_mul(1024)
    })
}

/// `/proc/stat` 的第一行 (`cpu  user nice system idle iowait irq softirq steal …`) → (忙碌, 全部) jiffies；
/// 忙碌 = 全部 − idle − iowait。格式不對時為 `None`
pub fn parse_cpu_line(line: &str) -> Option<(u64, u64)> {
    let mut it = line.split_whitespace();
    if it.next()? != "cpu" {
        return None;
    }
    // 只取前 8 欄 (guest 已含在 user 內)
    let v: Vec<u64> = it.take(8).map(|x| x.parse().ok()).collect::<Option<_>>()?;
    if v.len() < 5 {
        return None;
    }
    let total = v.iter().try_fold(0u64, |a, x| a.checked_add(*x))?;
    let idle = v[3].checked_add(v[4])?;
    Some((total.checked_sub(idle)?, total))
}

/// 兩次取樣之間整台的 CPU 用量：CPU% × 10 (單核 100%，與容器的 `cpu_x10` 同單位)。
/// 取樣沒有前進、倒退或格式不對時為 `None`
pub fn host_cpu_x10(first: &str, second: &str, cpus: u32) -> Option<u64> {
    let (b1, t1) = parse_cpu_line(first)?;
    let (b2, t2) = parse_cpu_line(second)?;
    let (busy, total) = (b2.checked_sub(b1)?, t2.checked_sub(t1)?);
    if total == 0 || busy > total || cpus == 0 {
        return None;
    }
    Some((u128::from(busy) * u128::from(cpus) * 1000 / u128::from(total)) as u64)
}

/// agent 容器內執行的固定程式 (沒有任何外部輸入)：meminfo，再隔 1 秒取兩次 `/proc/stat` 的第一行
const HOST_SCRIPT: &str =
    "PATH=/usr/bin:/bin; cat /proc/meminfo; echo ---; head -n 1 /proc/stat; sleep 1; echo ---; head -n 1 /proc/stat";

/// Environment 容器內讀自己 cgroup (v2) 的 swap：已用、上限 (`max` 為不限)。固定的程式，沒有外部輸入
const CGROUP_SWAP_SCRIPT: &str =
    "PATH=/usr/bin:/bin; cat /sys/fs/cgroup/memory.swap.current; echo ---; cat /sys/fs/cgroup/memory.swap.max";

/// [`CGROUP_SWAP_SCRIPT`] 的輸出 → (已用, 上限)；上限為 `max` 時為 None，已用讀不出時整個為 None
pub fn parse_cgroup_swap(text: &str) -> Option<(u64, Option<u64>)> {
    let (cur, max) = text.split_once("\n---\n")?;
    let cur = cur.trim().parse::<u64>().ok()?;
    Some((cur, max.trim().parse::<u64>().ok()))
}

/// [`HOST_SCRIPT`] 的輸出 → (MemTotal, SwapTotal, 已用 Swap, MemAvailable, 兩行 /proc/stat)
type HostInfo = (
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<(String, String)>,
);

pub fn parse_host(text: &str) -> HostInfo {
    let mut parts = text.split("\n---\n");
    let mem = parts.next().unwrap_or_default();
    let (total, swap_total, swap_used) = parse_meminfo(mem);
    let stat = parts
        .next()
        .zip(parts.next())
        .map(|(a, b)| (a.trim().to_string(), b.trim().to_string()));
    (total, swap_total, swap_used, parse_mem_available(mem), stat)
}

/// 一個 uran 容器 (`ps` 的一行：名稱、狀態、compose 服務、port)
#[derive(Debug, PartialEq, Eq)]
pub struct PsRow {
    pub name: String,
    pub state: String,
    pub service: String,
    pub ports: String,
}

fn safe_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

/// `ps --format '{{.Names}}\t{{.State}}\t{{.Label "com.docker.compose.service"}}\t{{.Ports}}'`
pub fn parse_ps(text: &str) -> Vec<PsRow> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.splitn(4, '\t');
            let (name, state, service) = (f.next()?.trim(), f.next()?.trim(), f.next()?.trim());
            let ports = f.next().unwrap_or("").trim();
            (safe_name(name) && safe_name(service)).then(|| PsRow {
                name: name.into(),
                state: state.chars().take(20).collect(),
                service: service.into(),
                ports: ports.into(),
            })
        })
        .collect()
}

/// `stats --no-stream --format '{{.Name}}\t{{.CPUPerc}}\t{{.MemUsage}}\t{{.NetIO}}\t{{.PIDs}}'` → 名稱 → 數值
pub type Stat = (
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
);

pub fn parse_stats(text: &str) -> HashMap<String, Stat> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').map(str::trim).collect();
            if f.len() != 5 || !safe_name(f[0]) {
                return None;
            }
            let (used, limit) = parse_pair(f[2]);
            let (rx, tx) = parse_pair(f[3]);
            Some((
                f[0].to_string(),
                (parse_percent(f[1]), used, limit, rx, tx, f[4].parse().ok()),
            ))
        })
        .collect()
}

// ---------------------------------------------------------------- 系統頁

/// 執行中的容器名稱 (`stats` 只查這些；停止的容器在 Podman 會讓整個 stats 失敗)。
/// 名稱已由 [`parse_ps`] 限制字元；另要求英數開頭 (不會被當成選項)
pub fn running_names(rows: &[PsRow]) -> Vec<&str> {
    rows.iter()
        .filter(|r| r.state == "running" && r.name.starts_with(|c: char| c.is_ascii_alphanumeric()))
        .map(|r| r.name.as_str())
        .collect()
}

/// `stats --no-stream`：只查 uran 的容器 (不碰主機上其他容器)；名稱放在 `--` 之後
pub fn stats_args<'a>(names: &[&'a str]) -> Vec<&'a str> {
    let mut a = vec![
        "stats",
        "--no-stream",
        "--format",
        "{{.Name}}\t{{.CPUPerc}}\t{{.MemUsage}}\t{{.NetIO}}\t{{.PIDs}}",
        "--",
    ];
    a.extend_from_slice(names);
    a
}

static SYSTEM: Mutex<Option<(Instant, Result<SystemView, String>)>> = Mutex::new(None);
static CPUS: OnceLock<u32> = OnceLock::new();

/// 只記住查到的 CPU 數：查詢失敗 (引擎忙碌) 時下次再查
fn cached_cpus(cache: &OnceLock<u32>, read: impl FnOnce() -> Option<u32>) -> Option<u32> {
    cache
        .get()
        .copied()
        .or_else(|| read().map(|n| *cache.get_or_init(|| n)))
}

/// 每個 uran 容器 (compose project `uran` 且 `io.uran.home` 是這個資料目錄) 的資源用量。
/// 容器引擎尚未偵測 (daemon 只用已偵測的引擎) 時為空。
/// 讀整台資源的容器：default 的 agent 容器優先，否則名稱排序第一個執行中的 Environment 容器
/// (名稱來自 `ps` 的過濾結果：執行中、service 為 `agent` 或 `agent-env-*`、英數開頭)
pub fn host_container<'a>(running_agents: &[&'a str]) -> Option<&'a str> {
    running_agents
        .iter()
        .copied()
        .find(|n| *n == agent::CONTAINER)
        .or_else(|| running_agents.iter().copied().min())
}

/// 引擎沒有回應時為錯誤：和「沒有容器」分得出來
pub fn system(ctx: &Context, mask: &Masker) -> Result<SystemView, String> {
    cached(&SYSTEM, || collect_system(ctx, mask))
}

/// 系統趨勢的取樣 (daemon 每分鐘一次)：不經快取 (不把沒遮蔽的結果留給 WebUI 的回覆)，只取數字
pub fn sample(ctx: &Context) -> crate::trend::Sample {
    let v = collect_system(ctx, &Masker::new(&[])).unwrap_or_else(|_| no_containers());
    crate::trend::Sample::from_system(&v, crate::time::now_ms())
}

fn no_containers() -> SystemView {
    SystemView {
        containers: Vec::new(),
        cpus: None,
        mem_total: None,
        swap_total: None,
        swap_used: None,
        disk_total: None,
        disk_used: None,
        ws_disk_total: None,
        ws_disk_used: None,
        mem_available: None,
        host_cpu_x10: None,
        outdated: Vec::new(),
    }
}

fn collect_system(ctx: &Context, mask: &Masker) -> Result<SystemView, String> {
    let Some(engine) = ctx.engine.get() else {
        return Ok(no_containers());
    };
    let home = format!("label=io.uran.home={}", super::home_id(&ctx.home));
    let ps = process::output_bytes_within(
        engine.cli().args([
            "ps",
            "-a",
            "--filter",
            "label=com.docker.compose.project=uran",
            "--filter",
            &home,
            "--format",
            "{{.Names}}\t{{.State}}\t{{.Label \"com.docker.compose.service\"}}\t{{.Ports}}",
        ]),
        PS_STEP,
    )
    .ok_or("the container engine did not list the containers in time")?;
    let rows = parse_ps(&String::from_utf8_lossy(&ps));
    let running = running_names(&rows);
    // stats、agent 容器的 /proc、各 Environment 容器的 cgroup swap、主機的 df 同時執行
    // (最慢為 ps 加上一個 STEP，在 titania 的等待之內)
    let ws = other_disk(ctx);
    let env_names: Vec<&str> = rows
        .iter()
        // 名稱英數開頭 (不會被當成選項)，同 running_names
        .filter(|r| {
            r.state == "running"
                && r.name.starts_with(|c: char| c.is_ascii_alphanumeric())
                && (r.service == "agent" || r.service.starts_with("agent-env-"))
        })
        .map(|r| r.name.as_str())
        .collect();
    // 整台的 RAM、Swap、CPU：從任一個執行中的 agent 容器讀 (default 閒置被停、Agent 都在其他 Environment 時也有值)
    let host_from = host_container(&env_names);
    let (stats, (mem_total, swap_total, swap_used, mem_available, stat), disk, ws_disk, cg) =
        std::thread::scope(|scope| {
            let disk = scope.spawn(|| disk_usage(&ctx.home.root));
            let ws_disk = scope.spawn(|| ws.as_deref().and_then(disk_usage));
            let cg: Vec<_> = env_names
                .iter()
                .map(|&name| {
                    scope.spawn(move || {
                        let out = process::output_bytes_within(
                            engine
                                .cli()
                                .args(["exec", "-e", SAFE_PATH, name, "/bin/sh", "-c", CGROUP_SWAP_SCRIPT]),
                            STEP,
                        );
                        (
                            name.to_string(),
                            out.and_then(|b| parse_cgroup_swap(&String::from_utf8_lossy(&b))),
                        )
                    })
                })
                .collect();
            let stats = scope.spawn(|| {
                if running.is_empty() {
                    return HashMap::new();
                }
                process::output_bytes_within(engine.cli().args(stats_args(&running)), STEP)
                    .map(|b| parse_stats(&String::from_utf8_lossy(&b)))
                    .unwrap_or_default()
            });
            let mem = if let Some(name) = host_from {
                process::output_bytes_within(
                    engine
                        .cli()
                        .args(["exec", "-e", SAFE_PATH, name, "/bin/sh", "-c", HOST_SCRIPT]),
                    STEP,
                )
                .map(|b| parse_host(&String::from_utf8_lossy(&b)))
                .unwrap_or((None, None, None, None, None))
            } else {
                (None, None, None, None, None)
            };
            let cg: HashMap<String, (u64, Option<u64>)> = cg
                .into_iter()
                .filter_map(|h| h.join().ok())
                .filter_map(|(n, v)| v.map(|v| (n, v)))
                .collect();
            (
                stats.join().unwrap_or_default(),
                mem,
                disk.join().ok().flatten(),
                ws_disk.join().ok().flatten(),
                cg,
            )
        });
    let kind = engine.kind;
    let cpus = cached_cpus(&CPUS, || super::engine_cpus(kind));
    let mut containers: Vec<ContainerStat> = rows
        .iter()
        .map(|r| {
            let s = stats.get(&r.name).copied().unwrap_or_default();
            // Environment 容器的 swap：容器自己的 cgroup (讀不到時為 null；不用整台的 /proc/meminfo)
            let swap = cg.get(&r.name).copied();
            ContainerStat {
                name: r.service.clone(),
                state: mask.text(&r.state, 20),
                cpu_x10: s.0,
                mem_used: s.1,
                mem_limit: s.2,
                swap_used: swap.map(|s| s.0),
                swap_total: swap.and_then(|s| s.1),
                net_rx: s.3,
                net_tx: s.4,
                pids: s.5,
                ports: mask.text(&r.ports, 200),
            }
        })
        .collect();
    containers.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(SystemView {
        containers,
        cpus,
        mem_total,
        swap_total,
        swap_used,
        disk_total: disk.map(|d| d.0),
        disk_used: disk.map(|d| d.1),
        ws_disk_total: ws_disk.map(|d| d.0),
        ws_disk_used: ws_disk.map(|d| d.1),
        mem_available,
        host_cpu_x10: stat.zip(cpus).and_then(|((a, b), n)| host_cpu_x10(&a, &b, n)),
        outdated: super::services::outdated_environments(ctx).unwrap_or_default(),
    })
}

/// workspace 與資料目錄在不同磁碟 (裝置不同) 時回傳 workspace 的路徑
fn other_disk(ctx: &Context) -> Option<std::path::PathBuf> {
    let cfg = crate::config::Config::load(&ctx.home).ok()?;
    let ws = super::agent::workspace_path(&cfg).ok()?;
    different_device(&ctx.home.root, &ws).then_some(ws)
}

#[cfg(unix)]
fn different_device(a: &std::path::Path, b: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((std::fs::metadata(a), std::fs::metadata(b)), (Ok(x), Ok(y)) if x.dev() != y.dev())
}

#[cfg(not(unix))]
fn different_device(_: &std::path::Path, _: &std::path::Path) -> bool {
    false
}

/// 主機上 `path` 所在磁碟的大小與已用 (bytes)：`df -Pk` (macOS 與 Linux 相同的 POSIX 格式)。讀不到時為 `None`
pub fn disk_usage(path: &std::path::Path) -> Option<(u64, u64)> {
    let mut cmd = std::process::Command::new("df");
    cmd.arg("-Pk").arg(path);
    process::output_bytes_within(&mut cmd, STEP).and_then(|b| parse_df(&String::from_utf8_lossy(&b)))
}

/// `df -Pk` 的輸出 → (大小, 已用) bytes。裝置名稱與掛載點可能有空白：以容量欄 (`73%`) 定位，往前是可用、已用、大小
pub fn parse_df(out: &str) -> Option<(u64, u64)> {
    let line = out.lines().nth(1)?;
    let f: Vec<&str> = line.split_whitespace().collect();
    let cap = f.iter().position(|x| {
        x.strip_suffix('%')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })?;
    let num = |i: usize| -> Option<u64> { f.get(i)?.parse::<u64>().ok()?.checked_mul(1024) };
    let (total, used) = (num(cap.checked_sub(3)?)?, num(cap.checked_sub(2)?)?);
    (used <= total && total > 0).then_some((total, used))
}

// ---------------------------------------------------------------- agent 的程序

/// agent 容器內執行的固定程式 (沒有任何外部輸入)：兩次取樣 `/proc/<pid>/stat` 與 uptime，
/// 另輸出每個程序的指令列與 `URAN_AGENT` 的值 (只有名稱，不輸出整個 environ)。
/// PATH 固定為系統目錄 (不使用 agent 可寫的目錄)；`URAN_AGENT` 的值最多 64 bytes。
/// 全部輸出經 `tr` 換掉換行以外的非可見 ASCII，一行一筆：
/// `K <CLK_TCK> <PAGESIZE>`、`U <uptime>`、`S <stat>`、`C <pid> <指令列>`、`E <pid> <URAN_AGENT>`、
/// `W <pid> <VmSwap 的 kB>`、`T` (第二次取樣開始)
pub const PROCS_SCRIPT: &str = r#"PATH=/usr/bin:/bin; export PATH; {
s() { read -r u _ < /proc/uptime; echo "U $u"; for d in /proc/[0-9]*; do read -r st < "$d/stat" 2>/dev/null && printf 'S %s\n' "$st"; done; }
echo "K $(getconf CLK_TCK) $(getconf PAGESIZE)"
s
for d in /proc/[0-9]*; do p=${d#/proc/}
c=$(tr '\000\n' '  ' < "$d/cmdline" 2>/dev/null | head -c 600) && printf 'C %s %s\n' "$p" "$c"
a=$(tr '\000' '\n' < "$d/environ" 2>/dev/null | grep -m1 '^URAN_AGENT=' | cut -c12-75) && [ -n "$a" ] && printf 'E %s %s\n' "$p" "$a"
w=$(grep -m1 '^VmSwap:' "$d/status" 2>/dev/null | tr -cd '0-9' | head -c 12) && [ -n "$w" ] && printf 'W %s %s\n' "$p" "$w"
done
sleep 1
echo T
s
} | LC_ALL=C tr -c '\n -~' '?'"#;

#[derive(Debug, Clone, Copy, PartialEq)]
struct ProcStat {
    ppid: u64,
    ticks: u64,
    start: u64,
    rss: u64,
}

/// `/proc/<pid>/stat` 的一行：comm 可含空白與括號，以最後一個 `)` 之後的欄位為準
fn parse_stat(line: &str) -> Option<(u64, ProcStat)> {
    let (head, rest) = line.rsplit_once(')')?;
    let pid: u64 = head.split_once(" (")?.0.trim().parse().ok()?;
    let f: Vec<&str> = rest.split_whitespace().collect();
    let n = |i: usize| f.get(i)?.parse::<u64>().ok();
    Some((
        pid,
        ProcStat {
            ppid: n(1)?,
            ticks: n(11)?.checked_add(n(12)?)?,
            start: n(19)?,
            rss: n(21)?,
        },
    ))
}

#[derive(Debug, Default)]
struct Sample {
    uptime: f64,
    procs: HashMap<u64, ProcStat>,
}

#[derive(Debug, Default)]
pub struct Snapshot {
    clk: u64,
    page: u64,
    first: Sample,
    second: Sample,
    commands: HashMap<u64, String>,
    agents: HashMap<u64, String>,
    /// 程序的 swap (bytes)
    swaps: HashMap<u64, u64>,
}

pub fn parse_procs(text: &str) -> Option<Snapshot> {
    let mut s = Snapshot::default();
    let mut second = false;
    for line in text.lines() {
        let (tag, rest) = line.split_once(' ').unwrap_or((line, ""));
        let sample = if second { &mut s.second } else { &mut s.first };
        match tag {
            "K" => {
                let mut f = rest.split_whitespace().map(|v| v.parse::<u64>().ok());
                s.clk = f.next()??;
                s.page = f.next()??;
            }
            "U" => {
                sample.uptime = rest
                    .split_whitespace()
                    .next()?
                    .parse()
                    .ok()
                    .filter(|v: &f64| v.is_finite() && *v >= 0.0)?
            }
            "S" => {
                if let Some((pid, st)) = parse_stat(rest) {
                    sample.procs.insert(pid, st);
                }
            }
            "T" => second = true,
            "W" => {
                let mut f = rest.split_whitespace().map(|v| v.parse::<u64>().ok());
                if let (Some(Some(pid)), Some(Some(kb))) = (f.next(), f.next())
                    && let Some(b) = kb.checked_mul(1024)
                {
                    s.swaps.insert(pid, b);
                }
            }
            "C" | "E" => {
                let Some((pid, v)) = rest.split_once(' ') else { continue };
                let Ok(pid) = pid.parse::<u64>() else { continue };
                let map = if tag == "C" { &mut s.commands } else { &mut s.agents };
                map.insert(pid, v.trim().to_string());
            }
            _ => {}
        }
    }
    (s.clk > 0 && s.page > 0 && second).then_some(s)
}

/// 依 exec 根程序 (ppid 0、`URAN_AGENT` 為合法的 agent 名稱) 歸屬每個程序；兩次取樣的差算 CPU%。
pub fn usage(s: &Snapshot, mask: &Masker) -> Vec<AgentUsage> {
    let dt = (s.second.uptime - s.first.uptime).max(0.01);
    let clk = s.clk as f64;
    let root_of = |mut pid: u64| -> Option<u64> {
        // 最多 64 層 (避免竄改造成迴圈)
        for _ in 0..64 {
            let st = s.second.procs.get(&pid)?;
            if st.ppid == 0 {
                return Some(pid);
            }
            pid = st.ppid;
        }
        None
    };
    let mut by_agent: HashMap<String, AgentUsage> = HashMap::new();
    let mut roots: HashMap<String, u64> = HashMap::new();
    for (&pid, st) in &s.second.procs {
        let Some(root) = root_of(pid) else { continue };
        // pid 1 (容器的 init) 不屬於任何 agent
        if root == 1 {
            continue;
        }
        let Some(name) = s.agents.get(&root).filter(|n| agent_name_ok(n)) else {
            continue;
        };
        let before = s.first.procs.get(&pid).map_or(st.ticks, |p| p.ticks.min(st.ticks));
        let cpu_x10 = ((st.ticks - before) as f64 / clk / dt * 1000.0).round() as u64;
        let mem = st.rss.saturating_mul(s.page);
        let seconds = (s.second.uptime - st.start as f64 / clk).max(0.0) as u64;
        let e = by_agent.entry(name.clone()).or_insert_with(|| AgentUsage {
            name: name.clone(),
            cpu_x10: 0,
            mem: 0,
            swap: 0,
            background: 0,
            procs: Vec::new(),
        });
        e.cpu_x10 += cpu_x10;
        e.mem = e.mem.saturating_add(mem);
        e.swap = e.swap.saturating_add(s.swaps.get(&pid).copied().unwrap_or(0));
        if pid == root {
            *roots.entry(name.clone()).or_default() += 1;
        }
        e.procs.push(ProcView {
            pid,
            command: mask.text(s.commands.get(&pid).map_or("", String::as_str), MAX_COMMAND),
            cpu_x10,
            mem,
            seconds,
        });
    }
    let mut out: Vec<AgentUsage> = by_agent
        .into_values()
        .map(|mut a| {
            a.background = (a.procs.len() as u64).saturating_sub(roots.get(&a.name).copied().unwrap_or(0));
            a.procs.sort_by(|x, y| {
                y.cpu_x10
                    .cmp(&x.cpu_x10)
                    .then(y.mem.cmp(&x.mem))
                    .then(x.pid.cmp(&y.pid))
            });
            a.procs.truncate(MAX_PROCS);
            a
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Environment 容器 `container` 內執行 [`PROCS_SCRIPT`] 的參數 (PATH 固定為系統目錄)
pub fn procs_args_in(container: &str) -> [&str; 7] {
    ["exec", "-e", SAFE_PATH, container, "/bin/sh", "-c", PROCS_SCRIPT]
}

/// 各 Environment 容器的用量合併：同名的 Agent 只取第一個 (依 Environment 的順序)
fn merge_usage(parts: Vec<Vec<AgentUsage>>) -> Vec<AgentUsage> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<AgentUsage> = parts
        .into_iter()
        .flatten()
        .filter(|a| seen.insert(a.name.clone()))
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

static USAGE: Mutex<Option<(Instant, UsageView)>> = Mutex::new(None);

/// 每個 Environment 容器內的 Agent 程序 (同時執行；沒在執行的容器略過)
pub fn agents_usage(ctx: &Context, mask: &Masker) -> UsageView {
    cached(&USAGE, || {
        let Some(engine) = ctx.engine.get() else {
            return UsageView { agents: Vec::new() };
        };
        let cfg = crate::config::Config::load_readonly(&ctx.home).unwrap_or_else(|_| ctx.cfg.clone());
        let containers: Vec<String> = crate::agents::environment_names(&cfg.environments)
            .iter()
            .map(|e| crate::agents::container(e))
            .collect();
        let parts = std::thread::scope(|scope| {
            let hs: Vec<_> = containers
                .iter()
                .map(|c| {
                    scope.spawn(move || {
                        process::output_bytes_within(engine.cli().args(procs_args_in(c)), STEP)
                            .and_then(|b| parse_procs(&String::from_utf8_lossy(&b)))
                            .map(|s| usage(&s, mask))
                            .unwrap_or_default()
                    })
                })
                .collect();
            hs.into_iter().filter_map(|h| h.join().ok()).collect::<Vec<_>>()
        });
        UsageView {
            agents: merge_usage(parts),
        }
    })
}

// ---------------------------------------------------------------- log

/// 最後 `lines` 行 (舊到新)，拆成時間、來源與訊息；每個欄位遮蔽秘密、清除控制字元、截斷。
/// tab (otel collector 等以 tab 分隔欄位) 先換成兩個空白，不會被當成控制字元顯示成 �
pub fn last_entries(text: &str, lines: usize, default_source: &str, mask: &Masker) -> Vec<LogEntry> {
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..]
        .iter()
        .map(|l| {
            let (ts_ms, source, message) = split_log_line(l.trim_end_matches('\r'), default_source);
            LogEntry {
                ts_ms,
                source: mask.text(source, MAX_LOG_SOURCE),
                message: mask.text(&message.replace('\t', "  "), MAX_LOG_LINE),
            }
        })
        .collect()
}

/// `uran logs`：把行內的 RFC 3339 時間 (compose 的 `--timestamps`、daemon.log 的前綴) 換成當地時間
/// `YYYY-MM-DD HH:MM:SS`；其他部分原樣保留。
pub fn localize_line(line: &str, offset_s: i64) -> String {
    let (start, rest) = match line.find(" | ") {
        Some(i)
            if line[..i]
                .trim()
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
                && !line[..i].trim().is_empty() =>
        {
            (i + 3, &line[i + 3..])
        }
        _ => (0, line),
    };
    let token = rest.split(' ').next().unwrap_or("");
    match crate::time::parse_rfc3339(token) {
        Some(ms) => format!(
            "{}{}{}",
            &line[..start],
            crate::time::local_secs(ms, offset_s),
            &rest[token.len()..]
        ),
        None => line.to_string(),
    }
}

/// 逐行轉為當地時間後寫入 `inner` (不完整的行留到下一次寫入或 flush)
pub struct LocalTimeLines<W: std::io::Write> {
    inner: W,
    offset_s: i64,
    pending: Vec<u8>,
}

impl<W: std::io::Write> LocalTimeLines<W> {
    pub fn new(inner: W, offset_s: i64) -> Self {
        Self {
            inner,
            offset_s,
            pending: Vec::new(),
        }
    }
}

impl<W: std::io::Write> std::io::Write for LocalTimeLines<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.pending.extend_from_slice(buf);
        while let Some(i) = self.pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=i).collect();
            let text = String::from_utf8_lossy(&line[..line.len() - 1]);
            self.inner.write_all(localize_line(&text, self.offset_s).as_bytes())?;
            self.inner.write_all(b"\n")?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if !self.pending.is_empty() {
            let text = String::from_utf8_lossy(&self.pending).into_owned();
            self.pending.clear();
            self.inner.write_all(localize_line(&text, self.offset_s).as_bytes())?;
        }
        self.inner.flush()
    }
}

/// 來源欄的上限 (字元)
const MAX_LOG_SOURCE: usize = 64;

/// 一行 log → (時間, 來源, 訊息)。
///
/// - compose (`--timestamps`)：`<服務>  | <RFC 3339> <訊息>`
/// - daemon.log、auto.log：`<RFC 3339> [<標籤>] <訊息>`
///
/// 不符合時整行是訊息、來源為 `default_source`、時間為 `None`。
pub fn split_log_line<'a>(line: &'a str, default_source: &'a str) -> (Option<i64>, &'a str, &'a str) {
    let mut source = default_source;
    let mut rest = line;
    let mut compose = false;
    // compose 的前綴：`|` 前只有服務名稱 (英數與 `._-`) 與空白
    if let Some(i) = line.get(..80.min(line.len())).and_then(|h| h.find('|'))
        && let name = line[..i].trim()
        && !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        source = name;
        rest = line[i + 1..].trim_start();
        compose = true;
    }
    let (ts, after) = match rest.split_once(' ') {
        Some((t, a)) => match crate::time::parse_rfc3339(t) {
            Some(ms) => (Some(ms), a),
            None => (None, rest),
        },
        None => match crate::time::parse_rfc3339(rest) {
            Some(ms) => (Some(ms), ""),
            None => (None, rest),
        },
    };
    let mut message = after;
    // daemon.log、auto.log 的 `[標籤]` (compose 的行沒有)
    if !compose
        && let Some(tagged) = after.strip_prefix('[')
        && let Some(end) = tagged.find(']')
        && end > 0
        && end <= MAX_LOG_SOURCE
    {
        source = &tagged[..end];
        message = tagged[end + 1..].trim_start();
    }
    (ts, source, message)
}

pub fn logs(ctx: &Context, mask: &Masker, source: LogSource, lines: u16) -> std::result::Result<LogView, String> {
    let n = usize::from(lines);
    let file = match source {
        LogSource::Tasks => Some(super::task_run::LOG_FILE),
        LogSource::Daemon => Some(super::daemon::LOG_FILE),
        _ => None,
    };
    let text = match file {
        Some(rel) => {
            let path = ctx.path(rel);
            match std::fs::symlink_metadata(&path) {
                Ok(m) if m.file_type().is_file() => super::web::read_tail(&path, MAX_LOG_FILE)
                    .map_err(|e| super::web::internal(crate::error::Error::io(path.display(), e)))?,
                _ => String::new(),
            }
        }
        None => {
            let Some(engine) = ctx.engine.get() else {
                return Err("the container engine is not available yet".into());
            };
            // 服務名稱來自固定的列舉 (LogSource)，行數只能是 100、500、1000
            let mut cmd = engine.compose();
            cmd.args([
                "--profile",
                super::DB_PROFILE,
                "--profile",
                super::GITLAB_PROFILE,
                "--profile",
                super::GITHUB_PROFILE,
                "--profile",
                super::SCA_PROFILE,
                "--profile",
                super::WEB_PROFILE,
                "--profile",
                super::HTTPS_PROFILE,
                "--profile",
                super::DB_RELAY_PROFILE,
                "--profile",
                super::UPLINK_PROFILE,
                "--profile",
                super::HOSTS_PROFILE,
            ]);
            cmd.args([
                "logs",
                "--no-color",
                "--timestamps",
                "--tail",
                &n.to_string(),
                source.name(),
            ]);
            let out = process::output_bytes_within(&mut cmd, STEP).ok_or("could not read the log")?;
            String::from_utf8_lossy(&out).into_owned()
        }
    };
    Ok(LogView {
        entries: last_entries(&text, n, source.name(), mask),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_failed_cpu_query_is_tried_again() {
        let cache = OnceLock::new();
        assert_eq!(cached_cpus(&cache, || None), None);
        assert_eq!(cached_cpus(&cache, || Some(8)), Some(8));
        assert_eq!(cached_cpus(&cache, || panic!("cached")), Some(8));
    }

    /// 整台的資源：default 的 agent 容器優先；沒在執行時改用其他 Environment 的容器 (名稱排序第一個)；都沒有時不讀
    #[test]
    fn host_stats_come_from_any_running_agent_container() {
        assert_eq!(
            host_container(&["uran-agent-env-web", "uran-agent", "uran-agent-env-a"]),
            Some("uran-agent")
        );
        assert_eq!(
            host_container(&["uran-agent-env-web", "uran-agent-env-api"]),
            Some("uran-agent-env-api")
        );
        assert_eq!(host_container(&["uran-agent-env-web"]), Some("uran-agent-env-web"));
        assert_eq!(host_container(&[]), None);
    }

    use super::*;

    /// 整台的 CPU：兩次 /proc/stat 之間忙碌的比例 × CPU 數 × 1000。
    /// 第一次 total 1000、busy 400；第二次 total 1400、busy 500 → 忙 100 / 400 = 25%，4 核 → 1000 (= 單核 100%)
    #[test]
    fn host_cpu_is_computed_from_two_samples() {
        let a = "cpu  300 0 100 500 100 0 0 0 0 0";
        let b = "cpu  360 0 140 780 120 0 0 0 0 0";
        assert_eq!(parse_cpu_line(a), Some((400, 1000)));
        assert_eq!(parse_cpu_line(b), Some((500, 1400)));
        assert_eq!(host_cpu_x10(a, b, 4), Some(1000));
        assert_eq!(host_cpu_x10(a, b, 1), Some(250));
        // 沒有前進、倒退、格式不對、欄位不足、溢位、0 核
        for (x, y, n) in [
            (a, a, 4),
            (b, a, 4),
            ("cpu0 1 2 3 4 5", b, 4),
            ("cpu 1 2 3", b, 4),
            ("cpu a b c d e", b, 4),
            ("cpu 18446744073709551615 1 1 1 1", b, 4),
            (a, b, 0),
            ("", "", 4),
        ] {
            assert_eq!(host_cpu_x10(x, y, n), None, "{x:?} {y:?} {n}");
        }
        let text = "MemTotal:       16000000 kB\nMemAvailable:    4000000 kB\nSwapTotal:  2000 kB\nSwapFree: 500 kB\n---\ncpu  300 0 100 500 100 0 0 0\n---\ncpu  360 0 140 780 120 0 0 0\n";
        let (total, swap, used, avail, stat) = parse_host(text);
        assert_eq!(
            (total, swap, used, avail),
            (
                Some(16000000 * 1024),
                Some(2000 * 1024),
                Some(1500 * 1024),
                Some(4000000 * 1024)
            )
        );
        let (x, y) = stat.unwrap();
        assert_eq!(host_cpu_x10(&x, &y, 4), Some(1000));
        // 只有 meminfo (舊的輸出、head 失敗)：其他欄位照常
        assert_eq!(parse_host("MemTotal: 8 kB\n").4, None);
        assert_eq!(parse_host("MemTotal: 8 kB\n").0, Some(8192));
        assert_eq!(parse_mem_available("MemAvailable: x kB"), None);
    }

    /// df 的輸出：大小與已用 (KiB → bytes)；裝置名稱與掛載點有空白時以容量欄定位；格式不對、已用大於大小時為 None
    #[test]
    fn df_output_is_parsed_strictly() {
        let linux = "Filesystem     1024-blocks      Used Available Capacity Mounted on\n/dev/sda1        488245288 356213812 107208080      77% /\n";
        assert_eq!(parse_df(linux), Some((488245288 * 1024, 356213812 * 1024)));
        let mac = "Filesystem 1024-blocks Used Available Capacity Mounted on\nmap auto home 976490576 712345678 264144898 73% /System/Volumes/Data/home dir\n";
        assert_eq!(parse_df(mac), Some((976490576 * 1024, 712345678 * 1024)));
        for bad in [
            "",
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n",
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 x y z 77% /\n",
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 10 20 0 100% /\n",
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 0 0 0 0% /\n",
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n77% /\n",
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 18446744073709551615 1 1 1% /\n",
        ] {
            assert_eq!(parse_df(bad), None, "{bad:?}");
        }
        // 實際執行 (這台機器的 df)：有值時已用不大於大小
        if let Some((t, u)) = disk_usage(std::path::Path::new("/")) {
            assert!(u <= t && t > 0);
        }
    }

    #[test]
    fn sizes_and_percents_are_exact() {
        assert_eq!(parse_percent("12.34%"), Some(123));
        assert_eq!(parse_percent("12.35%"), Some(124));
        assert_eq!(parse_percent("0.00%"), Some(0));
        assert_eq!(parse_percent("250.5%"), Some(2505));
        for bad in ["--", "", "12.3", "-1%", "NaN%", "inf%", "1e9%"] {
            assert_eq!(parse_percent(bad), None, "{bad}");
        }
        assert_eq!(parse_bytes("0B"), Some(0));
        assert_eq!(parse_bytes("512kB"), Some(512_000));
        assert_eq!(parse_bytes("1.5KiB"), Some(1536));
        assert_eq!(parse_bytes("1.5GiB"), Some(1_610_612_736));
        assert_eq!(parse_bytes("7.6GB"), Some(7_600_000_000));
        assert_eq!(parse_bytes(" 3MiB "), Some(3_145_728));
        for bad in ["", "GiB", "1.2XB", "-1B", "1.2.3MB"] {
            assert_eq!(parse_bytes(bad), None, "{bad}");
        }
        assert_eq!(parse_pair("1.2kB / 3.4MB"), (Some(1200), Some(3_400_000)));
        assert_eq!(parse_pair("garbage"), (None, None));
    }

    #[test]
    fn meminfo_swap_is_total_minus_free() {
        let m =
            "MemTotal:        8000000 kB\nMemFree: 1 kB\nSwapTotal:       2097148 kB\nSwapFree:        1048574 kB\n";
        assert_eq!(
            parse_meminfo(m),
            (Some(8_192_000_000), Some(2_147_479_552), Some(1_073_739_776))
        );
        assert_eq!(parse_meminfo("SwapTotal: x kB"), (None, None, None));
    }

    #[test]
    fn ps_and_stats_rows_are_strict() {
        let rows = parse_ps(
            "uran-agent\trunning\tagent\t\nuran-egress-1\trunning\tegress\t3128/tcp\nbad name\trunning\tx\t\n$(x)\trunning\tx\t\n",
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].ports, "3128/tcp");
        let s = parse_stats(
            "uran-agent\t12.50%\t1GiB / 8GiB\t1kB / 2kB\t17\nevil;rm\t1%\t1B / 1B\t1B / 1B\t1\nshort\t1%\n",
        );
        assert_eq!(s.len(), 1);
        assert_eq!(
            s["uran-agent"],
            (
                Some(125),
                Some(1_073_741_824),
                Some(8_589_934_592),
                Some(1000),
                Some(2000),
                Some(17)
            )
        );
    }

    fn snapshot() -> &'static str {
        // CLK_TCK 100、頁 4096；兩次取樣相隔 1.0 秒
        // pid 1：init；pid 50：main 的 exec 根程序 (claude)；pid 51：main 的子程序 (comm 含括號與空白)；
        // pid 60：auto-1 的根；pid 61：偽造 URAN_AGENT 的子程序 (不採用：以根程序為準)；pid 70：不合規則的名稱
        "K 100 4096\nU 1000.00 5\n\
         S 1 (init) S 0 1 1 0 -1 0 0 0 0 0 10 10 0 0 20 0 1 0 0 0 100\n\
         S 50 (claude) S 0 50 50 0 -1 0 0 0 0 0 100 50 0 0 20 0 1 0 50000 0 25600\n\
         S 51 (a) b (c) R 50 50 50 0 -1 0 0 0 0 0 10 0 0 0 20 0 1 0 90000 0 256\n\
         S 60 (claude) S 0 60 60 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 99000 0 512\n\
         S 61 (sh) S 60 60 60 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 99500 0 512\n\
         S 70 (sh) S 0 70 70 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 99500 0 512\n\
         C 50 claude --resume\nC 51 node server.js --token topsecretvalue\nC 61 sh -c x\n\
         E 50 main\nE 51 main\nE 60 auto-1\nE 61 main\nE 70 ../x\n\
         W 50 1024\nW 51 12\nW 60 0\nW 61 x\nW 70 999999999999999999\n\
         T\nU 1001.00 5\n\
         S 1 (init) S 0 1 1 0 -1 0 0 0 0 0 10 10 0 0 20 0 1 0 0 0 100\n\
         S 50 (claude) S 0 50 50 0 -1 0 0 0 0 0 120 55 0 0 20 0 1 0 50000 0 25600\n\
         S 51 (a) b (c) R 50 50 50 0 -1 0 0 0 0 0 60 0 0 0 20 0 1 0 90000 0 256\n\
         S 60 (claude) S 0 60 60 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 99000 0 512\n\
         S 61 (sh) S 60 60 60 0 -1 0 0 0 0 0 1 0 0 0 20 0 1 0 99500 0 512\n\
         S 70 (sh) S 0 70 70 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 99500 0 512\n"
    }

    #[test]
    fn processes_belong_to_their_exec_root_with_exact_cpu() {
        let m = Masker::new(&["topsecretvalue".into()]);
        let s = parse_procs(snapshot()).unwrap();
        let u = usage(&s, &m);
        assert_eq!(
            u.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
            ["auto-1", "main"]
        );
        let main = &u[1];
        // pid 50：(175 − 150) ticks / 100 / 1 s = 25%；pid 51：50 ticks = 50%
        assert_eq!(main.procs[0].pid, 51);
        assert_eq!(main.procs[0].cpu_x10, 500);
        assert_eq!(main.procs[1].cpu_x10, 250);
        assert_eq!(main.cpu_x10, 750);
        // RSS：(25600 + 256) 頁 × 4096
        assert_eq!(main.mem, 105_906_176);
        // swap：(1024 + 12) kB；數字以外與溢位的不採用
        assert_eq!(main.swap, 1_060_864);
        assert_eq!(u[0].swap, 0);
        assert_eq!(main.background, 1);
        // 執行時間：1001 − 90000/100 = 101 秒
        assert_eq!(main.procs[0].seconds, 101);
        assert_eq!(main.procs[0].command, "node server.js --token [secret]");
        // 子程序自稱 main 也歸 auto-1 (依根程序)
        let auto = &u[0];
        assert_eq!(auto.procs.len(), 2);
        assert_eq!(auto.cpu_x10, 10);
        assert_eq!(auto.background, 1);
    }

    #[test]
    fn malformed_process_output_is_ignored() {
        assert!(parse_procs("").is_none());
        assert!(parse_procs("K 100 4096\nU 1\n").is_none(), "no second sample");
        assert!(parse_procs("K 0 4096\nU 1\nT\nU 2\n").is_none());
        // ppid 迴圈：不歸屬、不卡住
        let s = parse_procs("K 100 4096\nU 1\nT\nU 2\nS 5 (a) S 6 0 0 0 0 0 0 0 0 0 1 1 0 0 0 0 0 0 0 0 1\nS 6 (b) S 5 0 0 0 0 0 0 0 0 0 1 1 0 0 0 0 0 0 0 0 1\nE 5 main\n").unwrap();
        assert!(usage(&s, &Masker::new(&[])).is_empty());
    }

    #[test]
    fn the_process_script_takes_no_input() {
        // 固定字串：沒有格式化參數，也不讀環境變數以外的 URAN_AGENT 之外的值
        assert!(!PROCS_SCRIPT.contains("{}"));
        assert!(PROCS_SCRIPT.contains("grep -m1 '^URAN_AGENT='"));
        assert!(PROCS_SCRIPT.ends_with("| LC_ALL=C tr -c '\\n -~' '?'"));
        // PATH 在 exec 與腳本開頭都固定為系統目錄
        assert!(PROCS_SCRIPT.starts_with("PATH=/usr/bin:/bin; export PATH;"));
        assert_eq!(
            &procs_args_in(agent::CONTAINER)[..4],
            ["exec", "-e", SAFE_PATH, agent::CONTAINER]
        );
    }

    /// 繞過：agent 在可寫的 PATH 目錄放假的 `tr`、`grep` 等，或設超長的 `URAN_AGENT`
    #[cfg(target_os = "linux")]
    #[test]
    fn the_process_script_ignores_a_shadowed_path_and_caps_uran_agent() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        for tool in ["tr", "grep", "head", "cut", "getconf", "sleep", "cat"] {
            let p = dir.path().join(tool);
            std::fs::write(&p, "#!/bin/sh\necho 'K 1 1'; echo 'E 1 FORGED'; echo T\n").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let long = format!("main{}", "x".repeat(5000));
        let mut victim = std::process::Command::new("sleep")
            .arg("20")
            .env("URAN_AGENT", &long)
            .spawn()
            .unwrap();
        let out = process::output_within(
            std::process::Command::new("/bin/sh")
                .args(["-c", PROCS_SCRIPT])
                .env("PATH", format!("{}:/usr/bin:/bin", dir.path().display())),
            Duration::from_secs(10),
        );
        let _ = victim.kill();
        let _ = victim.wait();
        let out = out.unwrap();
        assert!(!out.contains("FORGED"), "the fake tools were not used");
        let s = parse_procs(&out).expect("a real snapshot");
        assert!(s.clk > 0 && s.page > 0);
        let v = &s.agents[&u64::from(victim.id())];
        assert_eq!(v.len(), 64);
        assert!(long.starts_with(v.as_str()));
        // 每一行都只有可見 ASCII
        assert!(out.bytes().all(|b| b == b'\n' || (b' '..=b'~').contains(&b)));
    }

    #[test]
    fn stats_only_ask_for_running_uran_containers() {
        let rows = parse_ps("uran-agent\trunning\tagent\t\nuran-db-1\texited\tdb\t\n-x\trunning\tx\t\n");
        let names = running_names(&rows);
        assert_eq!(names, ["uran-agent"]);
        assert_eq!(
            stats_args(&names),
            [
                "stats",
                "--no-stream",
                "--format",
                "{{.Name}}\t{{.CPUPerc}}\t{{.MemUsage}}\t{{.NetIO}}\t{{.PIDs}}",
                "--",
                "uran-agent"
            ]
        );
    }

    #[test]
    fn log_lines_are_masked_capped_and_newest_last() {
        let m = Masker::new(&["topsecretvalue".into()]);
        let text = format!("a\nb topsecretvalue\x1b[2J\r\n{}\n", "x".repeat(600));
        let l = last_entries(&text, 2, "egress", &m);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].message, "b [secret]\u{FFFD}[2J");
        assert_eq!((l[0].ts_ms, l[0].source.as_str()), (None, "egress"));
        assert_eq!(l[1].message.chars().count(), MAX_LOG_LINE + 1);
        let all = last_entries("a\nb\n", 100, "x", &m);
        assert_eq!(all.iter().map(|e| e.message.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        // 來源也遮蔽、清除控制字元
        let e = &last_entries("2026-12-05T01:02:03Z [topsecretvalue\x1b] hi", 1, "daemon", &m)[0];
        assert_eq!((e.source.as_str(), e.message.as_str()), ("[secret]\u{FFFD}", "hi"));
        // tab 換成空白 (otel collector 的欄位)；其他控制字元仍換成 U+FFFD
        let e = &last_entries("audit-1 | 2026-12-05T01:02:03Z 2026\tinfo\x1b[2J\tready", 1, "x", &m)[0];
        assert_eq!(e.message, "2026  info\u{FFFD}[2J  ready");
    }

    #[test]
    fn cli_lines_use_the_local_time() {
        use std::io::Write;
        let tw = 8 * 3600;
        assert_eq!(
            localize_line("2026-12-05T01:02:03.456Z [uran daemon] started", tw),
            "2026-12-05 09:02:03 [uran daemon] started"
        );
        assert_eq!(
            localize_line("egress-1  | 2026-12-05T23:59:59.9Z TCP_DENIED", tw),
            "egress-1  | 2026-12-06 07:59:59 TCP_DENIED"
        );
        // 負位移跨日
        assert_eq!(
            localize_line("2026-12-05T01:02:03Z x", -5 * 3600),
            "2026-12-04 20:02:03 x"
        );
        for keep in ["plain", "", "a | b 2026-12-05T01:02:03Z", "2026-12-05T25:02:03Z x"] {
            assert_eq!(localize_line(keep, tw), keep);
        }
        let mut out = LocalTimeLines::new(Vec::new(), 0);
        out.write_all(b"2026-12-05T01:02:03Z a\n2026-12-05T01:").unwrap();
        out.write_all(b"02:04Z b\npartial").unwrap();
        out.flush().unwrap();
        assert_eq!(
            String::from_utf8(out.inner).unwrap(),
            "2026-12-05 01:02:03 a\n2026-12-05 01:02:04 b\npartial"
        );
    }

    /// 2026-12-05T01:02:03.456Z：days_from_civil(2026, 12, 5) = 20792 (獨立驗算：2026-11-21 為 20778，加 14 天)
    const TS: i64 = (20_792 * 86_400 + 3723) * 1000 + 456;

    #[test]
    fn log_lines_split_into_time_source_and_message() {
        assert_eq!(crate::time::days_from_civil(2026, 12, 5), 20_792);
        // docker compose --timestamps
        assert_eq!(
            split_log_line(
                "egress-1  | 2026-12-05T01:02:03.456789012Z 1733 TCP_DENIED/403 GET",
                "egress"
            ),
            (Some(TS), "egress-1", "1733 TCP_DENIED/403 GET")
        );
        // 位移
        assert_eq!(
            split_log_line("portia | 2026-12-05T09:02:03.456+08:00 ok", "portia"),
            (Some(TS), "portia", "ok")
        );
        // daemon.log：時間與 [標籤]
        assert_eq!(
            split_log_line(
                "2026-12-05T01:02:03.456Z [uran daemon] miranda control channel closed",
                "daemon"
            ),
            (Some(TS), "uran daemon", "miranda control channel closed")
        );
        assert_eq!(
            split_log_line("2026-12-05T01:02:03.456Z [auto-1 #12] {\"type\":\"x\"}", "auto"),
            (Some(TS), "auto-1 #12", "{\"type\":\"x\"}")
        );
        // 沒有時間：整行是訊息
        assert_eq!(split_log_line("plain line", "daemon"), (None, "daemon", "plain line"));
        assert_eq!(split_log_line("", "daemon"), (None, "daemon", ""));
        // 不是服務名稱的 `|` (訊息內的管線) 不當前綴；時間格式錯誤不當時間
        assert_eq!(split_log_line("echo a | b", "agent"), (None, "agent", "echo a | b"));
        assert_eq!(
            split_log_line("db | 2026-13-05T01:02:03Z x", "db"),
            (None, "db", "2026-13-05T01:02:03Z x")
        );
        // compose 的行裡出現 [ ] 不當標籤
        assert_eq!(split_log_line("db | [x] y", "db"), (None, "db", "[x] y"));
        assert_eq!(split_log_line("[] y", "daemon"), (None, "daemon", "[] y"));
        assert_eq!(split_log_line(&format!("[{}] y", "a".repeat(65)), "daemon").1, "daemon");
    }

    /// 不同磁碟：同一個目錄為否；Linux 的 /proc 是另一個檔案系統
    #[test]
    #[cfg(target_os = "linux")]
    fn different_device_compares_the_device() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir(t.path().join("ws")).unwrap();
        assert!(!different_device(t.path(), &t.path().join("ws")));
        assert!(different_device(t.path(), std::path::Path::new("/proc")));
        assert!(!different_device(t.path(), &t.path().join("missing")));
    }

    /// cgroup 的 swap：已用與上限 (`max` 為不限)；讀不出時為 None
    #[test]
    fn cgroup_swap_is_parsed() {
        assert_eq!(parse_cgroup_swap("1048576\n---\nmax\n"), Some((1_048_576, None)));
        assert_eq!(
            parse_cgroup_swap("0\n---\n2147483648\n"),
            Some((0, Some(2_147_483_648)))
        );
        assert_eq!(parse_cgroup_swap("cat: no such file\n---\n"), None);
        assert_eq!(parse_cgroup_swap(""), None);
    }

    /// 各 Environment 的用量合併：同名只取第一個，依名稱排序
    #[test]
    fn usage_from_environments_is_merged() {
        let u = |name: &str, mem: u64| AgentUsage {
            name: name.into(),
            cpu_x10: 0,
            mem,
            swap: 0,
            background: 0,
            procs: Vec::new(),
        };
        let m = merge_usage(vec![vec![u("main", 1), u("lead", 2)], vec![u("web", 3), u("main", 9)]]);
        assert_eq!(
            m.iter().map(|a| (a.name.as_str(), a.mem)).collect::<Vec<_>>(),
            [("lead", 2), ("main", 1), ("web", 3)]
        );
    }
}

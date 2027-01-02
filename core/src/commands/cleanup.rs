//! 定期清理 (`docs/configuration.md`「cleanup」)：套件快取、建置 image 的快取、agent 容器的暫存檔，與把清出的空間還給主機。
//!
//! 各項的間隔在 `cleanup.*_days`，0 為不清。由 daemon 的一個 thread 依序執行，WebUI 的「立即清理」也交給它，
//! 所以同時只做一項。第一次看到的項目從現在開始計時，更新 uran 後不會馬上刪東西。

use std::collections::BTreeMap;
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uran_web_proto::Username;
use uran_web_proto::settings::{CleanupItem, CleanupRun, CleanupView};

use super::web::{OpResult, audit_first, internal, load_cfg, to_value};
use super::{Context, build, clock, services, vm_files};
use crate::agents;
use crate::audit::Audit;
use crate::config::{CleanupConfig, Config};
use crate::engine::{Engine, Kind};
use crate::error::Result;
use crate::home::{self, Home};
use crate::lock::{self, Lock};
use crate::{process, sanitize, time};

const STATE_FILE: &str = "cleanup.toml";
/// 清空間的先做，最後才還給主機
const ORDER: [CleanupItem; 4] = [
    CleanupItem::PackageCache,
    CleanupItem::BuildCache,
    CleanupItem::Tmp,
    CleanupItem::Trim,
];
const EVERY: Duration = Duration::from_secs(60);
/// 失敗的多久後再試
const RETRY_MS: i64 = 60 * 60 * 1000;
/// 一個指令最久多久
const LONG: Duration = Duration::from_secs(30 * 60);
const SHORT: Duration = Duration::from_secs(60);
/// WebUI 的請求 15 秒逾時：超過就先回應，在背景做完
const ANSWER: Duration = Duration::from_secs(10);

/// 一項上次的情況
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Last {
    /// 這次的間隔從什麼時候算起
    since_ms: i64,
    tried_ms: i64,
    ran_ms: Option<i64>,
    /// 釋放多少；引擎沒有回報時不知道
    freed: Option<u64>,
    /// 沒有超過設定的大小而沒清時，目前的大小
    left: Option<u64>,
    /// 到時間了但現在不能清：在等什麼
    waiting: Option<String>,
    problem: Option<String>,
}

type State = BTreeMap<String, Last>;

/// 清完的結果
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Cleared {
    pub freed: Option<u64>,
    pub left: Option<u64>,
}

/// 沒有清的原因
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Stopped {
    /// 等一下再試，不算失敗
    Busy(String),
    Failed(String),
}

impl From<String> for Stopped {
    fn from(e: String) -> Self {
        Stopped::Failed(e)
    }
}

type Done = std::result::Result<Cleared, Stopped>;

fn name(item: CleanupItem) -> &'static str {
    item.as_str()
}

fn days(c: &CleanupConfig, item: CleanupItem) -> u32 {
    match item {
        CleanupItem::PackageCache => c.package_cache_days,
        CleanupItem::BuildCache => c.build_cache_days,
        CleanupItem::Tmp => c.tmp_days,
        CleanupItem::Trim => c.trim_days,
    }
}

/// 這台電腦有沒有這一項
fn usable(cfg: &Config, engine: Option<Kind>, item: CleanupItem) -> bool {
    match item {
        CleanupItem::PackageCache => cfg.agent.vm_cache,
        // 其他系統的 Podman 直接用主機的硬碟；Docker Desktop 與 OrbStack 自己會還
        CleanupItem::Trim => cfg!(target_os = "macos") && engine == Some(Kind::Podman),
        CleanupItem::BuildCache | CleanupItem::Tmp => true,
    }
}

fn is_due(last: &Last, days: u32, now: i64) -> bool {
    days > 0
        && now - last.since_ms >= i64::from(days) * time::DAY_MS
        && (last.problem.is_none() || (now - last.tried_ms).abs() >= RETRY_MS)
}

/// 記下一次的結果。等待中與失敗的不重新計時：可以清時馬上補做
fn record(last: &mut Last, done: &Done, now: i64) {
    last.tried_ms = now;
    (last.waiting, last.problem) = (None, None);
    match done {
        Ok(c) => {
            last.since_ms = now;
            last.ran_ms = Some(now);
            (last.freed, last.left) = (c.freed, c.left);
        }
        Err(Stopped::Busy(why)) => last.waiting = Some(why.clone()),
        Err(Stopped::Failed(why)) => last.problem = Some(why.chars().take(500).collect()),
    }
}

fn load(home: &Home) -> Result<State> {
    Ok(home::read_state_for_update(home, STATE_FILE)?.unwrap_or_default())
}

// ---------------------------------------------------------------- daemon

/// 使用者按的「立即清理」，與回報結果的地方
type Asked = (CleanupItem, Sender<std::result::Result<(), String>>);
static ASKED: Mutex<Vec<Asked>> = Mutex::new(Vec::new());
static WAKE: Condvar = Condvar::new();
static RUNNING: Mutex<Option<CleanupItem>> = Mutex::new(None);

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// daemon 的 thread
pub(super) fn watch(ctx: &Context) {
    loop {
        let asked = {
            let waiting = locked(&ASKED);
            let (mut asked, _) = WAKE
                .wait_timeout_while(waiting, EVERY, |a| a.is_empty())
                .unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *asked)
        };
        // 設定讀不到時不清：不知道使用者要不要
        let Ok(cfg) = Config::load_readonly(&ctx.home) else {
            for (_, answer) in asked {
                let _ = answer.send(Err("settings.toml cannot be read".into()));
            }
            continue;
        };
        for (item, answer) in asked {
            let done = clean(ctx, &cfg, item, true);
            let _ = answer.send(done.map(|_| ()).map_err(|e| match e {
                Stopped::Busy(why) | Stopped::Failed(why) => why,
            }));
        }
        tick(ctx, &cfg, |item| clean(ctx, &cfg, item, false));
    }
}

/// 到時間的各清一次
fn tick(ctx: &Context, cfg: &Config, mut clean: impl FnMut(CleanupItem) -> Done) {
    let engine = ctx.engine().ok().map(|e| e.kind);
    for item in ORDER {
        let now = time::now_ms();
        let due = update(&ctx.home, item, |last| {
            // 第一次看到，或時鐘往回調：從現在開始算
            if last.since_ms == 0 || last.since_ms > now {
                last.since_ms = now;
            }
            usable(cfg, engine, item) && is_due(last, days(&cfg.cleanup, item), now)
        });
        match due {
            Ok(true) => {
                let _ = clean(item);
            }
            Ok(false) => {}
            // 記不下結果時不清，否則每分鐘都清一次
            Err(e) => dlog!("cleanup: {}", sanitize::terminal_safe(&e.0)),
        }
    }
}

/// 改一項的紀錄；沒有改變時不寫檔
fn update<T>(home: &Home, item: CleanupItem, change: impl FnOnce(&mut Last) -> T) -> Result<T> {
    let mut all = load(home)?;
    let before = all.get(name(item)).cloned();
    let last = all.entry(name(item).into()).or_default();
    let out = change(last);
    if before.as_ref() != Some(&*last) {
        home::write_state(home, STATE_FILE, &all)?;
    }
    Ok(out)
}

/// 清一項並記下結果。`asked`：使用者按的 (稽核由 WebUI 的請求寫，也不看快取的大小)
fn clean(ctx: &Context, cfg: &Config, item: CleanupItem, asked: bool) -> Done {
    *locked(&RUNNING) = Some(item);
    let done = match item {
        CleanupItem::PackageCache => package_cache(ctx, if asked { 0 } else { cfg.cleanup.package_cache_min_gb }),
        CleanupItem::BuildCache => build_cache(ctx),
        // 平常不清的人按「立即清理」時，照預設的天數
        CleanupItem::Tmp => tmp(
            ctx,
            match cfg.cleanup.tmp_days {
                0 => CleanupConfig::default().tmp_days,
                d => d,
            },
        ),
        CleanupItem::Trim => trim(ctx),
    };
    *locked(&RUNNING) = None;
    let what = name(item);
    match &done {
        Ok(Cleared { left: Some(_), .. }) | Err(Stopped::Busy(_)) => {}
        Ok(c) => {
            dlog!(
                "cleanup: {what} done, {} bytes freed",
                c.freed.map_or("unknown".into(), |n| n.to_string())
            );
            if !asked {
                let record = Audit::open_host(&ctx.home.root)
                    .and_then(|a| a.try_record("cleanup", json!({"item": what, "freed": c.freed, "via": "daemon"})));
                if let Err(e) = record {
                    dlog!("audit: {}", sanitize::terminal_safe(&e.0));
                }
            }
        }
        Err(Stopped::Failed(why)) => dlog!("cleanup: {what}: {}", sanitize::terminal_safe(why)),
    }
    // 使用者按的當場就看到原因，之後也不會自動補做
    if asked && matches!(done, Err(Stopped::Busy(_))) {
        return done;
    }
    if let Err(e) = update(&ctx.home, item, |last| record(last, &done, time::now_ms())) {
        dlog!("cleanup: {}", sanitize::terminal_safe(&e.0));
    }
    done
}

// ---------------------------------------------------------------- 各項怎麼清

fn package_cache(ctx: &Context, min_gb: u32) -> Done {
    vm_files::clear_cache(ctx, u64::from(min_gb) * 1_000_000_000)
}

/// 只刪 uran 的 Containerfile 加了記號的：Podman 是 label，BuildKit 是每個階段的第一個指令與它之後的步驟。
/// 使用者其他專案的快取沒有記號，不會刪
fn build_cache(ctx: &Context) -> Done {
    // 建置時也持有這個鎖：不會刪到正在用的
    let _lock = Lock::acquire_at(&ctx.path(lock::START_FILE), "another uran is starting services")
        .map_err(|e| Stopped::Busy(e.0))?;
    let engine = ctx.engine().map_err(|e| e.0)?;
    match engine.kind {
        Kind::Podman => {
            let before = images_size(engine);
            prune_stages(engine)?;
            let freed = before.zip(images_size(engine)).map(|(a, b)| a.saturating_sub(b));
            Ok(Cleared { freed, left: None })
        }
        Kind::Docker => {
            prune_stages(engine)?;
            let freed = buildkit(|args| process::ask(engine.cli().args(args), b"", LONG, 64 * 1024 * 1024))?;
            Ok(Cleared {
                freed: Some(freed),
                left: None,
            })
        }
    }
}

/// 沒有 tag、也沒有被其他 image 使用的建置階段；不帶 `-a`，使用中的 image 與它的 layer 不動
fn stage_args() -> [String; 5] {
    [
        "image",
        "prune",
        "-f",
        "--filter",
        &format!("label={}", build::STAGE_LABEL),
    ]
    .map(String::from)
}

fn prune_stages(engine: &Engine) -> std::result::Result<(), String> {
    process::ask(engine.cli().args(stage_args()), b"", LONG, 8 * 1024 * 1024).map(|_| ())
}

/// Podman 的 image 合計的大小 (共用的 layer 只算一次)
fn images_size(engine: &Engine) -> Option<u64> {
    let mut cmd = engine.cli();
    let out = process::output_within(cmd.args(["system", "df", "--format", "{{.Type}} {{.RawSize}}"]), SHORT)?;
    out.lines().find_map(|l| l.strip_prefix("Images ")?.trim().parse().ok())
}

/// `docker buildx du --format json` 的一行
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct CacheRecord {
    #[serde(rename = "ID")]
    id: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    parents: Option<Vec<String>>,
    /// 也是某個 image 的 layer：刪了不會釋放空間
    #[serde(default)]
    shared: bool,
}

/// 有記號的紀錄與接在它後面的步驟
fn ours(records: &[CacheRecord]) -> Vec<&str> {
    let mut children: BTreeMap<&str, Vec<&CacheRecord>> = BTreeMap::new();
    for r in records {
        for p in r.parents.iter().flatten() {
            children.entry(p).or_default().push(r);
        }
    }
    let mut todo: Vec<&CacheRecord> = records
        .iter()
        .filter(|r| r.description.ends_with(&format!(" /bin/sh -c {}", build::STAGE_MARK)))
        .collect();
    let mut seen = std::collections::BTreeSet::new();
    while let Some(r) = todo.pop() {
        if seen.insert(r.id.as_str()) {
            todo.extend(children.get(r.id.as_str()).into_iter().flatten());
        }
    }
    records
        .iter()
        // id 會放進 filter 的 regex：只接受英數字
        .filter(|r| seen.contains(r.id.as_str()) && !r.shared && r.id.bytes().all(|b| b.is_ascii_alphanumeric()))
        .map(|r| r.id.as_str())
        .collect()
}

/// BuildKit 的快取，回傳釋放多少。一次最多 [`BATCH`] 筆；還有子步驟的要等子步驟刪掉，所以重複到沒有進展為止
fn buildkit(
    mut docker: impl FnMut(&[String]) -> std::result::Result<Vec<u8>, String>,
) -> std::result::Result<u64, String> {
    const BATCH: usize = 1000;
    let mut freed = 0;
    let mut before = usize::MAX;
    loop {
        let said = docker(&["buildx", "du", "--format", "json"].map(String::from))?;
        let records: Vec<CacheRecord> = String::from_utf8_lossy(&said)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(serde_json::from_str)
            .collect::<std::result::Result<_, _>>()
            .map_err(|e| format!("docker buildx du: {e}"))?;
        let ids = ours(&records);
        if ids.is_empty() || ids.len() >= before {
            return Ok(freed);
        }
        before = ids.len();
        for part in ids.chunks(BATCH) {
            let filter = format!("id~=^({})$", part.join("|"));
            let said = docker(&["buildx", "prune", "-f", "--filter", &filter].map(String::from))?;
            freed += String::from_utf8_lossy(&said)
                .lines()
                .find_map(|l| size(l.strip_prefix("Total:")?))
                .unwrap_or(0);
        }
    }
}

/// Docker 顯示的大小 (十進位)：`42.01MB`、`0B`
fn size(text: &str) -> Option<u64> {
    let text = text.trim();
    let at = text.find(|c: char| c.is_ascii_alphabetic())?;
    let unit = match text[at..].to_ascii_lowercase().as_str() {
        "b" => 1.0,
        "kb" => 1e3,
        "mb" => 1e6,
        "gb" => 1e9,
        "tb" => 1e12,
        _ => return None,
    };
    let n: f64 = text[..at].trim().parse().ok()?;
    (n.is_finite() && n >= 0.0).then(|| (n * unit).round() as u64)
}

/// 容器執行中的 Environment；一個都沒有時等待
pub(super) fn running(ctx: &Context) -> std::result::Result<Vec<String>, Stopped> {
    let cfg = ctx.applied();
    let mut out = Vec::new();
    let others = cfg.environments.keys().map(String::as_str);
    for env in std::iter::once(agents::DEFAULT_ENV).chain(others.filter(|e| *e != agents::DEFAULT_ENV)) {
        if services::environment_running(ctx, env).map_err(|e| e.0)? {
            out.push(env.to_string());
        }
    }
    if out.is_empty() {
        return Err(Stopped::Busy("no agent container is running".into()));
    }
    Ok(out)
}

/// 每個執行中的 agent 容器的 `/tmp`，以 agent 的身分刪除 `days` 天沒有使用的。停著的容器略過
fn tmp(ctx: &Context, days: u32) -> Done {
    let engine = ctx.engine().map_err(|e| e.0)?;
    let (mut freed, mut failed) = (0_u64, None);
    for env in running(ctx)? {
        match vm_files::clean_tmp(engine, &env, days) {
            Ok(n) => freed = n.saturating_add(freed),
            // 一個容器失敗時，其他的照清
            Err(why) => failed = Some(format!("{}: {why}", agents::container(&env))),
        }
    }
    match failed {
        Some(why) => Err(Stopped::Failed(why)),
        None => Ok(Cleared {
            freed: Some(freed),
            left: None,
        }),
    }
}

/// Podman machine 的硬碟檔案只會變大，要 `fstrim` 才會把刪掉的空間還給主機
fn trim(ctx: &Context) -> Done {
    let engine = ctx.engine().map_err(|e| e.0)?;
    let machine = match engine.kind {
        Kind::Podman => clock::current_machine(engine),
        Kind::Docker => None,
    }
    .ok_or_else(|| "uran does not use a Podman machine".to_string())?;
    let said = process::ask(&mut trim_command(engine, &machine), b"", LONG, 1024 * 1024)?;
    let freed = trimmed(&String::from_utf8_lossy(&said)).ok_or_else(|| "fstrim did not trim any disk".to_string())?;
    Ok(Cleared {
        freed: Some(freed),
        left: None,
    })
}

/// 結束碼 64：有的檔案系統不支援 (例如開機分割區)，其他的成功
fn trim_command(engine: &Engine, machine: &str) -> Command {
    let mut cmd = engine.cli();
    cmd.args(["machine", "ssh", machine, "sudo fstrim -av || test $? -eq 64"]);
    cmd
}

/// `/var: 1.2 GiB (1288490188 bytes) trimmed on /dev/vda4` 各行的合計；一行都沒有時為 `None`
fn trimmed(said: &str) -> Option<u64> {
    said.lines()
        .filter(|l| l.contains(" trimmed"))
        .filter_map(|l| l.split_once('(')?.1.split_once(" bytes)")?.0.parse::<u64>().ok())
        .reduce(u64::saturating_add)
}

// ---------------------------------------------------------------- WebUI

/// `cleanup.status`
pub(super) fn status(ctx: &Context) -> OpResult {
    let cfg = load_cfg(ctx)?;
    let all = load(&ctx.home).map_err(internal)?;
    let running = *locked(&RUNNING);
    let now = time::now_ms();
    let engine = ctx.engine().ok().map(|e| e.kind);
    let out: Vec<CleanupView> = ORDER
        .into_iter()
        .map(|item| {
            let last = all.get(name(item)).cloned().unwrap_or_default();
            let days = days(&cfg.cleanup, item);
            let next_ms = (days > 0 && last.since_ms > 0).then(|| last.since_ms + i64::from(days) * time::DAY_MS);
            let safe = |t: String| super::restart::without_paths(&ctx.home, &sanitize::terminal_safe(&t));
            CleanupView {
                item,
                usable: usable(&cfg, engine, item),
                running: running == Some(item),
                last_ms: last.ran_ms,
                freed: last.freed,
                left: last.left,
                next_ms,
                // 改了間隔後還沒到時間的，不算在等
                waiting: last.waiting.filter(|_| next_ms.is_some_and(|t| t <= now)).map(safe),
                problem: last.problem.map(safe),
            }
        })
        .collect();
    to_value(out)
}

/// `cleanup.run`：交給 daemon 的 thread。稽核先寫；[`ANSWER`] 內沒做完時先回應，結果看狀態
pub(super) fn run(ctx: &Context, actor: &Username, a: &CleanupRun) -> OpResult {
    audit_first(ctx, "cleanup", Some(actor), json!({"item": name(a.item)}))?;
    let answer = ask(a.item);
    match answer.recv_timeout(ANSWER) {
        Ok(Err(why)) => Err(super::restart::without_paths(&ctx.home, &sanitize::terminal_safe(&why))),
        Ok(Ok(())) | Err(_) => Ok(Value::Object(Default::default())),
    }
}

fn ask(item: CleanupItem) -> Receiver<std::result::Result<(), String>> {
    let (tx, rx) = channel();
    locked(&ASKED).push((item, tx));
    WAKE.notify_one();
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;
    const NOW: i64 = 1_798_000_000_000;

    fn last(since_ms: i64) -> Last {
        Last {
            since_ms,
            ..Last::default()
        }
    }

    #[test]
    fn each_item_has_its_own_interval_and_zero_turns_it_off() {
        let c = CleanupConfig {
            package_cache_days: 1,
            package_cache_min_gb: 9,
            build_cache_days: 2,
            tmp_days: 3,
            trim_days: 0,
        };
        assert_eq!(ORDER.map(|i| days(&c, i)), [1, 2, 3, 0]);
        assert!(!is_due(&last(NOW - 2 * DAY + 1), 2, NOW));
        assert!(is_due(&last(NOW - 2 * DAY), 2, NOW));
        assert!(!is_due(&last(0), 0, NOW));
    }

    /// 失敗的一小時後再試；等待中的每次都試。都不重新計時
    #[test]
    fn a_failed_one_waits_an_hour_and_a_busy_one_does_not() {
        let mut l = last(NOW - 7 * DAY);
        record(&mut l, &Err(Stopped::Failed("full".into())), NOW);
        assert_eq!(l.problem.as_deref(), Some("full"));
        assert!(!is_due(&l, 7, NOW + RETRY_MS - 1) && is_due(&l, 7, NOW + RETRY_MS));
        record(&mut l, &Err(Stopped::Busy("sessions".into())), NOW + RETRY_MS);
        assert_eq!((l.problem.clone(), l.waiting.as_deref()), (None, Some("sessions")));
        assert!(is_due(&l, 7, NOW + RETRY_MS) && l.ran_ms.is_none());
        let done = Cleared {
            freed: Some(5),
            left: None,
        };
        record(&mut l, &Ok(done), NOW + RETRY_MS);
        assert_eq!(
            (l.ran_ms, l.freed, l.waiting.clone()),
            (Some(NOW + RETRY_MS), Some(5), None)
        );
        assert!(!is_due(&l, 7, NOW + RETRY_MS) && is_due(&l, 7, NOW + RETRY_MS + 7 * DAY));
    }

    fn ctx(t: &tempfile::TempDir) -> Context {
        let home = Home::open_at(&t.path().canonicalize().unwrap().join("uran")).unwrap();
        Context::for_test(home, Config::default())
    }

    /// 第一次看到時只開始計時，更新後不會馬上清；狀態檔壞掉時什麼都不清
    #[test]
    fn nothing_is_cleaned_the_first_time_or_without_a_record() {
        let t = tempfile::tempdir().unwrap();
        let ctx = ctx(&t);
        let mut cfg = Config::default();
        cfg.agent.vm_cache = true;
        let ran = |cfg: &Config| {
            let mut ran = Vec::new();
            tick(&ctx, cfg, |i| {
                ran.push(i);
                Ok(Cleared::default())
            });
            ran
        };
        assert!(ran(&cfg).is_empty());
        let mut all = load(&ctx.home).unwrap();
        assert_eq!(all.len(), 4);
        for l in all.values_mut() {
            l.since_ms -= 400 * DAY;
        }
        home::write_state(&ctx.home, STATE_FILE, &all).unwrap();
        // 測試沒有容器引擎：不是 Podman machine 時沒有 trim
        assert_eq!(
            ran(&cfg),
            [CleanupItem::PackageCache, CleanupItem::BuildCache, CleanupItem::Tmp]
        );
        cfg.agent.vm_cache = false;
        cfg.cleanup.tmp_days = 0;
        assert_eq!(ran(&cfg), [CleanupItem::BuildCache]);
        // 時鐘往回調：重新計時，不會停住
        for l in all.values_mut() {
            l.since_ms = time::now_ms() + 400 * DAY;
        }
        home::write_state(&ctx.home, STATE_FILE, &all).unwrap();
        assert!(ran(&cfg).is_empty());
        assert!(load(&ctx.home).unwrap().values().all(|l| l.since_ms <= time::now_ms()));
        std::fs::write(ctx.path("state/cleanup.toml"), "tmp = 3").unwrap();
        assert!(ran(&cfg).is_empty());
    }

    /// 建置中 (另一個 uran 持有鎖) 不清；清不成的留在狀態
    #[test]
    fn the_build_cache_waits_for_a_running_build() {
        let t = tempfile::tempdir().unwrap();
        let ctx = ctx(&t);
        let held = Lock::acquire_at(&ctx.path(lock::START_FILE), "x").unwrap();
        let done = clean(&ctx, &Config::default(), CleanupItem::BuildCache, false);
        assert!(matches!(done, Err(Stopped::Busy(_))), "{done:?}");
        assert!(load(&ctx.home).unwrap()["build_cache"].waiting.is_some());
        drop(held);
        // 沒有引擎
        let done = clean(&ctx, &Config::default(), CleanupItem::BuildCache, false);
        assert!(matches!(done, Err(Stopped::Failed(_))), "{done:?}");
    }

    /// 使用者按的沒清成時當場回覆，不留「等待中」；改了間隔後也不顯示
    #[test]
    fn waiting_is_only_shown_when_it_is_due() {
        let (_t, ctx) = services::tests::fake_docker("true", "true");
        let cfg = Config::default();
        let done = clean(&ctx, &cfg, CleanupItem::Tmp, true);
        assert_eq!(done, Err(Stopped::Busy("no agent container is running".into())));
        assert!(load(&ctx.home).unwrap().is_empty());
        assert!(clean(&ctx, &cfg, CleanupItem::Tmp, false).is_err());
        let shown = |since_ms| {
            update(&ctx.home, CleanupItem::Tmp, |l| l.since_ms = since_ms).unwrap();
            status(&ctx).unwrap()[2].clone()
        };
        assert_eq!(shown(time::now_ms())["waiting"], Value::Null);
        assert_eq!(
            shown(time::now_ms() - 8 * DAY)["waiting"],
            "no agent container is running"
        );
    }

    /// 容器可以亂報大小：存得進狀態檔，不會每分鐘重做
    #[test]
    fn a_container_cannot_report_a_size_that_cannot_be_saved() {
        let script = "case \"$*\" in ps*) echo uran-agent ;; *) echo '{\"bytes\":18446744073709551615}' ;; esac";
        let (_t, ctx) = services::tests::fake_docker("true", script);
        let done = clean(&ctx, &Config::default(), CleanupItem::Tmp, false).unwrap();
        assert_eq!(done.freed, Some(1 << 53));
        assert!(load(&ctx.home).unwrap()["tmp"].ran_ms.is_some());
    }

    /// 在執行中的容器清，default 停著時用其他的；有程式正在使用快取時等待
    #[test]
    fn the_package_cache_uses_any_running_container_and_waits_for_programs() {
        let run = |busy: &str| {
            let script = format!(
                "echo \"$*\" >> $DIR/calls; case \"$*\" in ps*agent-web*) echo uran-agent-web ;; ps*) ;; *cache-busy*) echo '{{\"busy\":{busy}}}' ;; *) echo '{{\"bytes\":7}}' ;; esac"
            );
            let (t, mut ctx) = services::tests::fake_docker("true", &script);
            ctx.cfg.environments.insert("web".into(), Default::default());
            let done = package_cache(&ctx, 10);
            (done, std::fs::read_to_string(t.path().join("calls")).unwrap())
        };
        let (done, calls) = run("false");
        assert_eq!(done.unwrap().freed, Some(7));
        assert_eq!(calls.lines().filter(|l| l.starts_with("exec ")).count(), 2, "{calls}");
        assert!(
            calls.contains("uran-agent-web /") && calls.trim_end().ends_with("clear-cache 10000000000"),
            "{calls}"
        );
        let (done, calls) = run("true");
        assert!(matches!(done, Err(Stopped::Busy(why)) if why.contains("package cache")));
        assert!(!calls.contains("clear-cache"), "{calls}");
    }

    #[test]
    fn pruning_is_limited_to_marked_stages() {
        assert_eq!(
            stage_args(),
            ["image", "prune", "-f", "--filter", "label=io.uran.build=uran"]
        );
    }

    fn rec(id: &str, description: &str, parents: &[&str], shared: bool) -> Value {
        json!({"ID": id, "Description": description, "Parents": parents, "Shared": shared, "Size": "1MB", "Type": "regular"})
    }

    /// 只有記號之後的步驟；其他專案的同樣指令、共用的 base image、別人文字裡提到記號的都不刪
    #[test]
    fn only_steps_after_the_mark_are_ours() {
        const MARK: &str = "mount / from exec /bin/sh -c : uran-build";
        let all = [
            rec("base", "pulled from docker.io/library/alpine:3.23", &[], false),
            rec("mark", MARK, &["base"], true),
            rec("dir", "[build 3/5] WORKDIR /src", &["mark"], false),
            rec(
                "run",
                "mount / from exec /bin/sh -c cargo build --release --locked",
                &["dir"],
                false,
            ),
            rec("theirs", "[build 2/4] WORKDIR /src", &["base"], false),
            rec(
                "theirrun",
                "mount / from exec /bin/sh -c cargo build --release --locked",
                &["theirs"],
                false,
            ),
            rec(
                "quote",
                "mount / from exec /bin/sh -c echo : uran-build too",
                &["base"],
                false,
            ),
            rec("copy", "[x 2/2] COPY : uran-build", &["base"], false),
            rec("bad|.*", "[build 4/5] COPY a b", &["mark"], false),
            json!({"ID": "ctx", "Description": "local source for context", "Parents": null}),
        ];
        let all: Vec<CacheRecord> = all.into_iter().map(|v| serde_json::from_value(v).unwrap()).collect();
        assert_eq!(ours(&all), ["dir", "run"]);
    }

    /// 刪到沒有進展為止：使用中的刪不掉時不會一直重複
    #[test]
    fn buildkit_stops_when_nothing_more_goes_away() {
        let mark = rec("m", "mount / from exec /bin/sh -c : uran-build", &[], false);
        let run = |stuck: usize| {
            let mut left = 2;
            let mut calls = Vec::new();
            let freed = buildkit(|args| {
                calls.push(args.join(" "));
                if args[1] == "du" {
                    let ids = (0..left).map(|i| rec(&format!("r{i}"), "x", &["m"], false).to_string());
                    return Ok([mark.to_string()]
                        .into_iter()
                        .take(left)
                        .chain(ids)
                        .collect::<Vec<_>>()
                        .join("\n")
                        .into());
                }
                left = stuck;
                Ok(b"ID\tSIZE\nr0 \t1.5MB\nTotal:\t1.5MB\n".to_vec())
            })
            .unwrap();
            (freed, calls)
        };
        let (freed, calls) = run(0);
        assert_eq!(freed, 1_500_000);
        assert_eq!(
            calls,
            [
                "buildx du --format json",
                "buildx prune -f --filter id~=^(m|r0|r1)$",
                "buildx du --format json"
            ]
        );
        assert_eq!(run(2).1.len(), 3);
        assert!(buildkit(|_| Ok(b"not json".to_vec())).is_err());
        assert!(buildkit(|_| Err("no buildx".into())).is_err());
    }

    #[test]
    fn sizes_are_read_as_docker_prints_them() {
        for (text, n) in [
            ("\t42.01MB", 42_010_000),
            ("0B", 0),
            ("8.295kB", 8_295),
            (" 1.5GB ", 1_500_000_000),
        ] {
            assert_eq!(size(text), Some(n), "{text:?}");
        }
        for bad in ["", "MB", "12", "1 XB", "-1MB", "1.2.3MB"] {
            assert_eq!(size(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn trimming_adds_up_every_disk() {
        let said = "/var: 1.2 GiB (1288490188 bytes) trimmed on /dev/vda4\n/boot: 200 MiB (209715200 bytes) trimmed on /dev/vda3\n";
        assert_eq!(trimmed(said), Some(1_498_205_388));
        assert_eq!(trimmed("/var: 0 B (0 bytes) trimmed on /dev/vda4"), Some(0));
        assert_eq!(trimmed("fstrim: /boot: the discard operation is not supported"), None);
        let engine = Engine::new(Kind::Podman, std::path::Path::new("/nonexistent"));
        let cmd = trim_command(&engine, "dev");
        let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(args, ["machine", "ssh", "dev", "sudo fstrim -av || test $? -eq 64"]);
    }

    /// 「立即清理」交給 daemon 的 thread
    #[test]
    fn a_request_reaches_the_thread() {
        let rx = ask(CleanupItem::Trim);
        let (item, tx) = locked(&ASKED).pop().unwrap();
        assert_eq!(item, CleanupItem::Trim);
        tx.send(Err("busy".into())).unwrap();
        assert_eq!(rx.recv().unwrap(), Err("busy".into()));
    }
}

//! 環境元件 (`environments.<名稱>.components`)：從官方 image 取出 Node.js、Python、Rust、.NET 與 Playwright 的 Chromium 的檔案，放進
//! `env-components` volume，唯讀掛在 agent 容器的 `/opt/env` (docs/architecture.md「環境元件」)。
//!
//! - 主機的容器引擎 pull 官方 image，之後只用解析到的 digest；`create` (不啟動) 後以 `cp` 取出檔案，
//!   由一次性的 env-store (沒有網路與 capability) 寫入 volume。只有 Rust 會執行官方 image 內的程式 (補裝 clippy、rustfmt)
//! - 已安裝的版本記在 `state/env-components.toml`；同一個版本由所有 Environment 共用
//! - 建立未滿 [`MIN_AGE_DAYS`] 天的 image 拒絕，除非使用者確認 (供應鏈攻擊通常幾天內會被發現)
//! - 鎖的順序：[`LOCK`] (整個安裝) → [`EGRESS_LOCK`] 或全域鎖；持有全域鎖時只嘗試取得 [`LOCK`]，不等待

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uran_web_proto::{Component, ComponentKind, parse_components, valid_component_version};

use super::{COMPONENTS_PROFILE as PROFILE, Context, services};
use crate::agents::{self, Inherit};
use crate::cli::EnvComponentsCmd;
use crate::config::Config;
use crate::engine::Kind;
use crate::error::{Error, Result};
use crate::lock::Lock;
use crate::sanitize::terminal_safe;
use crate::{home, process, time};

/// 安裝、更新、移除一次一個
const LOCK: &str = "state/env-components.lock";
/// 使用 egress-components 的一次一個 (用完即移除，不影響進行中的)
const EGRESS_LOCK: &str = "state/env-components-egress.lock";
const STATE: &str = "env-components.toml";
const EGRESS: &str = "egress-components";
/// 取出檔案用的容器 (不啟動；Rust 補裝元件時才執行)
const SOURCE: &str = "uran-env-source";
/// image 建立未滿幾天時拒絕
pub const MIN_AGE_DAYS: i64 = 3;
const DAY_MS: i64 = 24 * 3600 * 1000;
/// 勾選 Rust 時可一併開放的網域 (Portia 不支援 Cargo)
pub const CRATES_DOMAINS: [&str; 2] = ["index.crates.io", "static.crates.io"];
/// 版本清單的快取時間
const VERSIONS_TTL: Duration = Duration::from_secs(3600);
const PULL_TIMEOUT: Duration = Duration::from_secs(1200);
const COPY_TIMEOUT: Duration = Duration::from_secs(600);
const STEP_TIMEOUT: Duration = Duration::from_secs(120);

/// 已安裝的版本
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Installed {
    /// 完整的版本 (image 的環境變數)，例如 `26.3.0`
    pub version: String,
    pub digest: String,
    /// 引擎列出的所有 digest：Podman 除了 index 的，另列出各架構 manifest 的 (比對有沒有更新時任一個相同就算)
    pub digests: Vec<String>,
    /// volume 內的位置 (`<種類>/<完整版本>-<digest 前 12 碼>`)
    pub key: String,
    pub created_ms: i64,
    pub installed_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct State {
    /// `<種類>@<版本>` → 安裝的內容
    components: BTreeMap<String, Installed>,
    /// slot → 目前寫在 volume 的清單 ([`lines`])
    rendered: BTreeMap<String, String>,
}

fn load(home: &home::Home) -> Result<State> {
    Ok(home::read_state_for_update(home, STATE)?.unwrap_or_default())
}

/// 已安裝的內容 (顯示用；讀不到時為空)
pub fn installed(home: &home::Home) -> BTreeMap<String, Installed> {
    home::read_state::<State>(home, STATE).unwrap_or_default().components
}

/// 官方 image：repository 與 tag。bookworm：trixie 的 OpenSSL 比 agent image 的 (Ubuntu 24.04) 新，Python 的 ssl 載入不了
fn image(t: &Component) -> (&'static str, String) {
    let v = &t.version;
    match t.kind {
        ComponentKind::Node => ("docker.io/library/node", format!("{v}-bookworm-slim")),
        ComponentKind::Python => ("docker.io/library/python", format!("{v}-slim-bookworm")),
        ComponentKind::Rust => ("docker.io/library/rust", format!("{v}-slim-bookworm")),
        ComponentKind::Dotnet => ("mcr.microsoft.com/dotnet/sdk", v.clone()),
        // noble：與 agent image 同一版 Ubuntu，取出的函式庫才能用
        ComponentKind::Playwright => ("mcr.microsoft.com/playwright", format!("v{v}-noble")),
    }
}

/// image 內要取出的目錄，與記著完整版本的環境變數 (Playwright 沒有：tag 就是完整版本)
fn layout(kind: ComponentKind) -> (&'static [&'static str], &'static str) {
    match kind {
        ComponentKind::Node => (
            &["/usr/local/bin", "/usr/local/lib", "/usr/local/include"],
            "NODE_VERSION",
        ),
        ComponentKind::Python => (
            &["/usr/local/bin", "/usr/local/lib", "/usr/local/include"],
            "PYTHON_VERSION",
        ),
        ComponentKind::Rust => (&["/usr/local/rustup/toolchains"], "RUST_VERSION"),
        ComponentKind::Dotnet => (&["/usr/share/dotnet"], "DOTNET_SDK_VERSION"),
        ComponentKind::Playwright => (
            &[
                "/ms-playwright",
                "/usr/share/fonts",
                "/usr/share/fontconfig",
                "/etc/fonts",
            ],
            "",
        ),
    }
}

/// Chromium 需要的系統函式庫所在 (agent image 沒有)；由 env-store 留下用到的
fn library_dir(arch: &str) -> Option<&'static str> {
    match arch {
        "amd64" => Some("/usr/lib/x86_64-linux-gnu"),
        "arm64" => Some("/usr/lib/aarch64-linux-gnu"),
        _ => None,
    }
}

/// `10.0` 涵蓋的完整版本，由新到舊的前幾個：官方一直重建最新的那個，它建立未滿 [`MIN_AGE_DAYS`] 天時用前一個。
/// Playwright 只有完整版本的 tag，一律由此選
fn full_versions(t: &Component, available: &[String]) -> Vec<Component> {
    available
        .iter()
        .filter(|v| exact(v) && covers(&t.version, v))
        .take(3)
        .map(|v| Component {
            kind: t.kind,
            version: v.clone(),
        })
        .collect()
}

/// 完整版本 (三段)
fn exact(version: &str) -> bool {
    version.split('.').count() == 3
}

fn valid_digest(d: &str) -> bool {
    d.strip_prefix("sha256:")
        .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// `want` (`26`) 涵蓋 `full` (`26.3.0`)：以 `.` 分段比對
fn covers(want: &str, full: &str) -> bool {
    full == want || full.strip_prefix(want).is_some_and(|r| r.starts_with('.'))
}

/// `image inspect` 的結果
#[derive(Debug, Clone, PartialEq, Eq)]
struct Image {
    digest: String,
    digests: Vec<String>,
    created_ms: i64,
    version: String,
    arch: String,
}

/// 由 `image inspect --format '{{json .}}'` 取 digest、建立時間與完整版本；缺少或不符時拒絕
fn parse_inspect(t: &Component, raw: &str) -> Result<Image> {
    let bad = |what: &str| Error::new(format!("{t}: the image has no usable {what}"));
    let v: Value = serde_json::from_str(raw.trim()).map_err(|_| bad("metadata"))?;
    let (repo, _) = image(t);
    // Docker 省略 `docker.io/library/`，Podman 不省略
    let short = repo.strip_prefix("docker.io/library/").unwrap_or(repo);
    let digests: Vec<String> = v["RepoDigests"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|r| r.split_once('@'))
        .filter(|(r, d)| (*r == repo || *r == short) && valid_digest(d))
        .map(|(_, d)| d.to_string())
        .collect();
    let digest = digests.first().cloned().ok_or_else(|| bad("digest"))?;
    let created_ms = v["Created"]
        .as_str()
        .and_then(services::parse_image_created)
        .ok_or_else(|| bad("creation time"))?;
    let name = format!("{}=", layout(t.kind).1);
    let version = if t.kind == ComponentKind::Playwright {
        Some(t.version.as_str())
    } else {
        v["Config"]["Env"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find_map(|e| e.strip_prefix(&name))
    };
    let version = version
        .filter(|x| valid_component_version(x) && x.contains('.') && covers(&t.version, x))
        .ok_or_else(|| bad("version"))?
        .to_string();
    Ok(Image {
        digest,
        digests,
        created_ms,
        version,
        arch: v["Architecture"].as_str().unwrap_or_default().to_string(),
    })
}

/// 建立未滿 [`MIN_AGE_DAYS`] 天 (或建立時間在未來) 的 image 拒絕
fn check_age(t: &Component, created_ms: i64, now_ms: i64) -> Result<()> {
    let age = now_ms.saturating_sub(created_ms);
    if age >= MIN_AGE_DAYS * DAY_MS {
        return Ok(());
    }
    Err(Error::new(format!(
        "{t}: the official image was built {} day(s) ago; uran waits {MIN_AGE_DAYS} days so that a compromised release can be noticed. \
         Try again later, or install it now with --allow-recent",
        age.max(0) / DAY_MS
    )))
}

fn key(t: &Component, i: &Image) -> String {
    format!("{}/{}-{}", t.kind.name(), i.version, &i.digest[7..19])
}

/// Environment 在 volume 的清單 (env-store 的 `render`)：每行 `<種類> <要求的版本> <完整版本> <key>`；還沒安裝的略過
fn lines(components: &[String], state: &State) -> String {
    parse_components(components)
        .unwrap_or_default()
        .iter()
        .filter_map(|t| {
            let i = state.components.get(&t.to_string())?;
            Some(format!("{} {} {} {}\n", t.kind.name(), t.version, i.version, i.key))
        })
        .collect()
}

/// 每個 Environment 的 slot 與元件
fn slots(cfg: &Config) -> Vec<(u32, Vec<String>)> {
    agents::environment_names(&cfg.environments)
        .iter()
        .map(|n| match agents::environment(&cfg.environments, n) {
            Some(e) => (e.slot, e.components.clone()),
            None => (0, Vec::new()),
        })
        .collect()
}

// ---------------------------------------------------------------- 容器

/// 一次性容器的結果
struct Finished {
    code: Option<i32>,
    stdout: String,
    /// stderr 的開頭 (最多 [`MAX_STDERR`])，見 [`reason`]
    stderr: String,
}

/// 保留多少 stderr
const MAX_STDERR: u64 = 64 * 1024;

/// 執行並等結束 (有時間上限)：`input` 送進 stdin。stderr 照常輸出，另外保留開頭
fn run(cmd: &mut std::process::Command, input: Input, timeout: Duration) -> Result<Finished> {
    let what = "the container engine";
    let (stdin, data) = match input {
        Input::Text(t) => (Stdio::piped(), Some(t)),
        Input::Pipe(p) => (p, None),
    };
    let mut child = cmd
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::io(what, e))?;
    let messages = child.stderr.take().map(|err| std::thread::spawn(move || relay(err)));
    let writer = child.stdin.take().zip(data).map(|(mut pipe, t)| {
        std::thread::spawn(move || {
            let _ = pipe.write_all(t.as_bytes());
        })
    });
    let reader = child.stdout.take().map(|out| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.take(process::MAX_OUTPUT as u64).read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        })
    });
    let start = Instant::now();
    let code = loop {
        match child.try_wait().map_err(|e| Error::io(what, e))? {
            Some(st) => break st.code(),
            None if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::new(format!(
                    "{what} did not finish within {}s",
                    timeout.as_secs()
                )));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    if let Some(w) = writer {
        let _ = w.join();
    }
    Ok(Finished {
        code,
        stdout: reader.and_then(|r| r.join().ok()).unwrap_or_default(),
        stderr: messages.and_then(|m| m.join().ok()).unwrap_or_default(),
    })
}

/// 邊讀邊寫到自己的 stderr (終端機或 daemon.log)，回傳開頭
fn relay(mut from: impl Read) -> String {
    let (mut kept, mut buf) = (Vec::new(), [0; 8192]);
    while let Ok(n @ 1..) = from.read(&mut buf) {
        let _ = std::io::stderr().write_all(&buf[..n]);
        let room = (MAX_STDERR as usize).saturating_sub(kept.len());
        kept.extend_from_slice(&buf[..n.min(room)]);
    }
    String::from_utf8_lossy(&kept).into_owned()
}

/// 失敗的原因：stderr 去掉 compose 的進度與提示、色碼與控制字元後接成一行；沒有內容時為結束碼
fn reason(done: &Finished) -> String {
    const MAX_CHARS: usize = 300;
    let lines: Vec<String> = done
        .stderr
        .lines()
        .map(|l| terminal_safe(&without_colors(l)).trim().to_string())
        .filter(|l| !l.is_empty() && !compose_noise(l))
        .collect();
    if lines.is_empty() {
        return match done.code {
            Some(c) => format!("exit status {c}"),
            None => "stopped by a signal".into(),
        };
    }
    lines.join("; ").chars().take(MAX_CHARS).collect()
}

/// compose 自己的輸出，不是失敗的原因
fn compose_noise(line: &str) -> bool {
    let progress = ["Container ", "Volume ", "Network "]
        .iter()
        .any(|p| line.starts_with(p))
        && ["Creating", "Created", "Starting", "Started"]
            .iter()
            .any(|s| line.ends_with(s));
    progress
        || line.contains("Executing external compose provider")
        || line.contains("level=warning")
        // `podman compose` 重複整個指令與結束碼
        || line.starts_with("Error: executing ") && line.contains("exit status")
}

/// 去掉終端機的色碼 (`ESC [ 數字 m`)
fn without_colors(line: &str) -> String {
    let mut parts = line.split("\x1b[");
    let mut out = parts.next().unwrap_or_default().to_string();
    for p in parts {
        let rest = p.trim_start_matches(|c: char| c.is_ascii_digit() || c == ';');
        out.push_str(rest.strip_prefix('m').unwrap_or(p));
    }
    out
}

enum Input {
    Text(String),
    Pipe(Stdio),
}

fn store_args<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut v = vec!["--profile", PROFILE, "run", "--rm", "-T", "env-store"];
    v.extend(args);
    v
}

fn store(ctx: &Context, args: &[&str], input: Input) -> Result<Finished> {
    run(ctx.engine()?.compose().args(store_args(args)), input, COPY_TIMEOUT)
}

/// env-store 的結束碼：volume 的擁有者不是容器內的 root
const NOT_OWNED: i32 = 4;

/// 參數固定在 `runtime/compose.yml`，這裡不加任何參數
const OWNER_ARGS: [&str; 6] = ["--profile", PROFILE, "run", "--rm", "-T", "env-owner"];

/// [`store`]；Podman 5.0 到 5.2 第一次掛載時把 volume 的擁有者設成 agent，遇到時改回 root 再重試一次
fn store_text(ctx: &Context, args: &[&str], input: &str) -> Result<Finished> {
    let podman = ctx.engine()?.kind == Kind::Podman;
    retry_owned(
        podman,
        || store(ctx, args, Input::Text(input.to_string())),
        || {
            eprintln!("[uran] fixing the owner of the env-components volume");
            let done = run(
                ctx.engine()?.compose().args(OWNER_ARGS),
                Input::Text(String::new()),
                STEP_TIMEOUT,
            )?;
            if done.code == Some(0) {
                return Ok(());
            }
            Err(Error::new(format!(
                "cannot fix the owner of the env-components volume: {}",
                reason(&done)
            )))
        },
    )
}

/// 只有 Podman 而且結束碼是 [`NOT_OWNED`] 才修正，最多一次
fn retry_owned(
    podman: bool,
    mut work: impl FnMut() -> Result<Finished>,
    fix: impl FnOnce() -> Result<()>,
) -> Result<Finished> {
    let done = work()?;
    if !podman || done.code != Some(NOT_OWNED) {
        return Ok(done);
    }
    fix()?;
    work()
}

fn store_failed(what: &str, done: &Finished) -> Error {
    Error::new(format!("env-store {what} failed: {}", reason(done)))
}

fn store_ok(ctx: &Context, args: &[&str], input: String) -> Result<()> {
    let done = store_text(ctx, args, &input)?;
    match done.code {
        Some(0) => Ok(()),
        _ => Err(store_failed(args[0], &done)),
    }
}

fn remove_source(ctx: &Context) {
    if let Ok(e) = ctx.engine() {
        let _ = process::succeeds(e.cli().args(["rm", "-f", SOURCE]));
    }
}

fn remove_egress(ctx: &Context) {
    let gone = ctx
        .engine()
        .is_ok_and(|e| process::succeeds(e.compose().args(["--profile", PROFILE, "rm", "-fs", EGRESS])));
    if !gone {
        eprintln!("warning: could not remove {EGRESS}; run `uran down` to stop it");
    }
}

/// 把停止的容器裡的 `path` 以 tar 送進 env-store (引擎的 `cp` 不執行容器內的程式)
fn copy(ctx: &Context, path: &str, key: &str) -> Result<()> {
    let mut cp = ctx
        .engine()?
        .cli()
        .args(["cp", &format!("{SOURCE}:{path}"), "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| Error::io("the container engine", e))?;
    let out = cp.stdout.take().map_or_else(Stdio::null, Stdio::from);
    let stored = store(ctx, &["extract", key], Input::Pipe(out));
    // env-store 先失敗時 cp 會因 pipe 關閉而結束；仍在執行 (逾時) 時終止
    if !matches!(&stored, Ok(d) if d.code == Some(0)) {
        let _ = cp.kill();
    }
    let copied = cp.wait().is_ok_and(|s| s.success());
    let stored = stored?;
    match stored.code {
        Some(0) if copied => Ok(()),
        Some(0) => Err(Error::new(format!("cannot copy {path} from the image"))),
        _ => Err(Error::new(format!(
            "cannot copy {path} from the image: {}",
            reason(&stored)
        ))),
    }
}

/// 取得一個版本。`older`：官方目前的 image 太新時，改用它涵蓋的前一個完整版本
fn obtain(ctx: &Context, t: &Component, have: &State, allow_recent: bool, older: bool) -> Result<Installed> {
    choose(
        t,
        have,
        older,
        || versions(ctx, t.kind),
        |c| obtain_exact(ctx, c, have, allow_recent),
    )
}

/// [`obtain`] 選版本的規則；`list` 查 registry 的 tag，`get` 取得一個版本 (內層的錯誤是建立未滿 [`MIN_AGE_DAYS`] 天)
fn choose(
    t: &Component,
    have: &State,
    older: bool,
    list: impl FnOnce() -> Result<Vec<String>>,
    mut get: impl FnMut(&Component) -> Result<std::result::Result<Installed, Error>>,
) -> Result<Installed> {
    let only_full = t.kind == ComponentKind::Playwright;
    let mut recent = None;
    if !only_full || exact(&t.version) {
        match get(t)? {
            Ok(i) => return Ok(i),
            Err(why) => recent = Some(why),
        }
    }
    if !exact(&t.version) && (older || only_full) {
        for c in full_versions(t, &list()?) {
            // 退回的就是已安裝的：不再下載。使用者要求更新時說明為什麼沒有換
            if let Some(why) = &recent
                && let Some(i) = have.components.get(&t.to_string()).filter(|i| i.version == c.version)
            {
                return if older {
                    Ok(Installed {
                        installed_ms: time::now_ms(),
                        ..i.clone()
                    })
                } else {
                    Err(Error::new(why.0.clone()))
                };
            }
            match get(&c)? {
                Ok(i) => {
                    if let Some(why) = &recent {
                        eprintln!("[uran] {}; using {} instead", why.0, i.version);
                    }
                    return Ok(i);
                }
                Err(why) => recent = recent.or(Some(why)),
            }
        }
    }
    Err(recent.unwrap_or_else(|| Error::new(format!("{t}: no such version"))))
}

/// pull → 檢查 → 取出；內層的錯誤是建立未滿 [`MIN_AGE_DAYS`] 天。`have` 中已有相同 image 的 (含別的寫法，例如 `rust@1.100` 與 `rust@1.100.1`) 不重做
fn obtain_exact(
    ctx: &Context,
    t: &Component,
    have: &State,
    allow_recent: bool,
) -> Result<std::result::Result<Installed, Error>> {
    let engine = ctx.engine()?;
    let (repo, tag) = image(t);
    let name = format!("{repo}:{tag}");
    let had = process::succeeds(engine.cli().args(["image", "inspect", &name]));
    eprintln!("[uran] pulling {name}");
    process::run_timeout(engine.cli().args(["pull", "-q", &name]), PULL_TIMEOUT).map_err(|e| {
        Error::new(format!(
            "{t}: cannot pull {name} (no such version, or the registry cannot be reached): {}",
            e.0
        ))
    })?;
    let out = (|| {
        let raw = process::output_timeout(
            engine.cli().args(["image", "inspect", "--format", "{{json .}}", &name]),
            STEP_TIMEOUT,
        )?;
        let img = parse_inspect(t, &raw)?;
        let key = key(t, &img);
        if let Some(h) = same_image(t, &img, have) {
            // 已是最新的：時間也更新 (過舊的提醒重新計算)
            return Ok(Ok(Installed {
                digests: img.digests,
                installed_ms: time::now_ms(),
                ..h.clone()
            }));
        }
        if !allow_recent && let Err(why) = check_age(t, img.created_ms, time::now_ms()) {
            return Ok(Err(why));
        }
        eprintln!("[uran] installing {} {} ({})", t.kind.name(), img.version, img.digest);
        let mut paths = layout(t.kind).0.to_vec();
        if t.kind == ComponentKind::Playwright {
            paths.push(library_dir(&img.arch).ok_or_else(|| Error::new(format!("{t}: unsupported architecture")))?);
        }
        extract(ctx, t, &format!("{repo}@{}", img.digest), &key, &paths)?;
        Ok(Ok(Installed {
            version: img.version,
            digest: img.digest,
            digests: img.digests,
            key,
            created_ms: img.created_ms,
            installed_ms: time::now_ms(),
        }))
    })();
    // 官方 image 已不需要；使用者原本就有的不動
    if !had {
        let _ = process::succeeds(engine.cli().args(["image", "rm", &name]));
    }
    out
}

/// 已安裝的同一個 image：檔案可能正在使用，不重新取出
fn same_image<'a>(t: &Component, img: &Image, have: &'a State) -> Option<&'a Installed> {
    let kind = format!("{}/", t.kind.name());
    have.components.values().find(|h| {
        h.key.starts_with(&kind) && h.version == img.version && h.digests.iter().any(|d| img.digests.contains(d))
    })
}

/// 由固定 digest 的 image 取出檔案，寫進 volume 的 `key`
fn extract(ctx: &Context, t: &Component, pinned: &str, key: &str, paths: &[&str]) -> Result<()> {
    remove_source(ctx);
    let out = (|| {
        if t.kind == ComponentKind::Rust {
            add_rust_components(ctx, pinned)?;
        } else {
            process::run_timeout(ctx.engine()?.cli().args(create_args(pinned)), STEP_TIMEOUT)?;
        }
        store_ok(ctx, &["begin", key], String::new())?;
        for path in paths {
            copy(ctx, path, key)?;
        }
        store_ok(ctx, &["commit", key], String::new())
    })();
    remove_source(ctx);
    out
}

/// 只建立、不啟動的容器 (image 的程式不會執行)
fn create_args(pinned: &str) -> [&str; 9] {
    [
        "create",
        "--name",
        SOURCE,
        "--pull",
        "never",
        "--network",
        "none",
        pinned,
        "true",
    ]
}

/// 官方的 rust image 沒有 clippy、rustfmt：在它的容器執行 `rustup component add` (沒有掛載與 capability，
/// 只經 egress-components 連 static.rust-lang.org，由 rustup 驗證 SHA-256)，停止後再取出
fn add_rust_components(ctx: &Context, pinned: &str) -> Result<()> {
    let _egress = Lock::wait_at(&ctx.path(EGRESS_LOCK), "another uran is using egress-components", 600)?;
    let mut cmd = ctx.engine()?.compose();
    cmd.env("URAN_ENV_RUST_IMAGE", pinned).args(rust_args());
    let res = process::run_timeout(&mut cmd, COPY_TIMEOUT);
    remove_egress(ctx);
    res.map_err(|e| Error::new(format!("cannot add clippy and rustfmt: {}", e.0)))
}

fn rust_args() -> [&'static str; 12] {
    [
        "--profile",
        PROFILE,
        "run",
        "-T",
        "--name",
        SOURCE,
        "env-rust",
        "rustup",
        "component",
        "add",
        "clippy",
        "rustfmt",
    ]
}

/// 有 session，或執行中的 agent 容器裡有程式正在用 `/opt/env` 的檔案；確認不了時視為有
fn in_use(ctx: &Context, cfg: &Config) -> bool {
    if !super::agent::live_session_list(&ctx.path(home::STATE)).is_empty() {
        return true;
    }
    agents::environment_names(&cfg.environments)
        .iter()
        .any(|env| match services::environment_running(ctx, env) {
            Ok(false) => false,
            Ok(true) => ctx.engine().map_or(true, |e| {
                let mut cmd = e.cli();
                cmd.args(["exec", &agents::container(env), "/bin/sh", "-c", USES_VOLUME]);
                process::output_timeout(&mut cmd, STEP_TIMEOUT).map_or(true, |out| out.trim() != "free")
            }),
            Err(_) => true,
        })
}

/// 執行檔與載入的函式庫都在 maps；`/proc` 只看得到自己容器的程式
const USES_VOLUME: &str =
    "if /bin/cat /proc/[0-9]*/maps 2>/dev/null | /bin/grep -q /opt/env/; then echo used; else echo free; fi";

/// volume 的內容對齊設定：清單不同的 Environment 重寫 (`force` 時全部)，沒有 session 時清掉不再使用的版本。
/// volume 裡找不到的版本 (volume 被刪除) 從 `state` 拿掉並回傳
fn render(ctx: &Context, cfg: &Config, state: &mut State, force: bool) -> Result<Vec<String>> {
    let slots = slots(cfg);
    let mut missing = Vec::new();
    let mut changed = false;
    for (slot, components) in &slots {
        let id = slot.to_string();
        let want = lines(components, state);
        let now = state.rendered.get(&id);
        if now == Some(&want) && !force || now.is_none() && want.is_empty() {
            continue;
        }
        let done = store_text(ctx, &["render", &id], &want)?;
        match done.code {
            Some(0) => {
                state.rendered.insert(id, want);
                changed = true;
            }
            Some(3) => {
                let gone = parse_missing(&done.stdout);
                if gone.is_empty() {
                    return Err(store_failed("render", &done));
                }
                state.components.retain(|_, i| !gone.contains(&i.key));
                state.rendered.remove(&id);
                missing.extend(gone);
            }
            _ => return Err(store_failed("render", &done)),
        }
    }
    let stale: Vec<String> = state
        .rendered
        .keys()
        .filter(|s| !slots.iter().any(|(n, _)| n.to_string() == **s))
        .cloned()
        .collect();
    // 舊版的檔案可能還有 session 或背景程式 (`uran-bg`) 在用：留到下次
    if missing.is_empty() && (changed || !stale.is_empty()) && !in_use(ctx, cfg) {
        let used: Vec<String> = slots.iter().flat_map(|(_, t)| t.clone()).collect();
        state.components.retain(|k, _| used.contains(k));
        for s in &stale {
            state.rendered.remove(s);
        }
        store_ok(ctx, &["gc"], gc_input(state))?;
    }
    Ok(missing)
}

/// env-store `render` 回報的 `missing <key>`，一行一個
fn parse_missing(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| l.strip_prefix("missing "))
        .map(str::to_string)
        .collect()
}

fn gc_input(state: &State) -> String {
    let slots = state.rendered.keys().map(|s| format!("slot {s}\n"));
    slots
        .chain(state.components.values().map(|i| format!("{}\n", i.key)))
        .collect()
}

/// 建立 agent 容器前：volume 的內容依設定重寫 (Environment 新增、刪除，上次寫入失敗；volume 被刪除時才會發現)。
/// 呼叫端持有全域鎖：安裝正在進行時不等，由它寫入。失敗只警告，agent 仍可使用 image 內的版本
pub fn sync(ctx: &Context) {
    let Ok(_lock) = Lock::acquire_at(&ctx.path(LOCK), "another component installation is running") else {
        return;
    };
    let res = load(&ctx.home).and_then(|mut state| {
        let before = state.clone();
        let missing = render(ctx, &ctx.cfg, &mut state, true)?;
        if state != before {
            home::write_state(&ctx.home, STATE, &state)?;
        }
        if missing.is_empty() {
            Ok(())
        } else {
            Err(Error::new(
                "some versions are gone; run `uran env components <environment> update`",
            ))
        }
    });
    if let Err(e) = res {
        eprintln!("warning: development components: {}", terminal_safe(&e.0));
    }
}

/// 補裝失敗後隔多久再試
const RETRY_MISSING: Duration = Duration::from_secs(3600);

/// core daemon：在背景裝設定裡有、還沒安裝的元件 (升級後由 image 內建改成元件的、volume 被刪除的)。
/// 進行中與失敗的原因和從環境頁安裝的一樣顯示；失敗時 [`RETRY_MISSING`] 後再試
pub fn watch(ctx: &Context) {
    let mut tried: BTreeMap<String, (Vec<Component>, Instant)> = BTreeMap::new();
    loop {
        if let Err(e) = install_missing(ctx, &mut tried) {
            dlog!("development components: {}", terminal_safe(&e.0));
        }
        std::thread::sleep(Duration::from_secs(20));
    }
}

fn install_missing(ctx: &Context, tried: &mut BTreeMap<String, (Vec<Component>, Instant)>) -> Result<()> {
    let (cfg, state) = (Config::load_readonly(&ctx.home)?, load(&ctx.home)?);
    for env in agents::environment_names(&cfg.environments) {
        let list = missing(&cfg, &state, &env);
        if list.is_empty() {
            tried.remove(&env);
            continue;
        }
        let waiting = tried
            .get(&env)
            .is_some_and(|(l, at)| *l == list && at.elapsed() < RETRY_MISSING);
        // 服務還沒起來時下一輪再看
        if waiting || services::require_services(ctx).is_err() {
            continue;
        }
        // 畫面以工作的清單顯示勾選：給完整的，不只缺的
        let names = agents::environment(&cfg.environments, &env)
            .map(|e| e.components.clone())
            .unwrap_or_default();
        let target = env.clone();
        if spawn(ctx, &env, names, move |ctx| {
            install_all(ctx, |cfg, state| missing(cfg, state, &target))
        }) {
            tried.insert(env, (list, Instant::now()));
        }
    }
    Ok(())
}

/// `uran start --rebuild`：使用中的 Playwright 換成最新的，因為舊的 Chromium 有已知漏洞。失敗只警告。
/// 呼叫端不可持有全域鎖
pub fn refresh_browsers(ctx: &Context) {
    if let Err(e) = install_all(ctx, browsers) {
        eprintln!("[uran] warning: development components: {}", terminal_safe(&e.0));
    }
}

/// 安裝或更新 `pick` 選出的；一個失敗不影響其他的，錯誤合併回傳
fn install_all(ctx: &Context, pick: impl Fn(&Config, &State) -> Vec<Component>) -> Result<()> {
    // 沒有要裝的：不等鎖
    if pick(&Config::load_readonly(&ctx.home)?, &load(&ctx.home)?).is_empty() {
        return Ok(());
    }
    let _lock = Lock::wait_at(&ctx.path(LOCK), "another component installation is running", 1800)?;
    let (cfg, mut state) = (Config::load_readonly(&ctx.home)?, load(&ctx.home)?);
    let list = pick(&cfg, &state);
    // 已是最新的不必再下載 (Playwright 的 image 約 1 GB)
    let known: Vec<String> = list
        .iter()
        .map(ToString::to_string)
        .filter(|t| state.components.contains_key(t))
        .collect();
    let current = if known.is_empty() {
        Vec::new()
    } else {
        unchanged(&registry_digests(ctx, &known)?, &state.components)
    };
    let mut failed = Vec::new();
    for t in &list {
        let name = t.to_string();
        if current.contains(&name) {
            if let Some(i) = state.components.get_mut(&name) {
                i.installed_ms = time::now_ms();
            }
            continue;
        }
        let res = obtain(ctx, t, &state, false, true);
        let mut event = json!({"component": name, "ok": res.is_ok(), "allow_recent": false, "via": "auto"});
        if let Ok(i) = &res {
            event["version"] = json!(i.version);
            event["digest"] = json!(i.digest);
        }
        audit(ctx, "env_component_install", event)?;
        match res {
            Ok(i) => {
                state.components.insert(name, i);
                home::write_state(&ctx.home, STATE, &state)?;
            }
            Err(e) => failed.push(e.0),
        }
    }
    // volume 裡不見的從紀錄拿掉，下一輪補裝
    render(ctx, &cfg, &mut state, false)?;
    home::write_state(&ctx.home, STATE, &state)?;
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Error::new(failed.join("; ")))
    }
}

/// Environment 的設定裡有、還沒安裝的
fn missing(cfg: &Config, state: &State, env: &str) -> Vec<Component> {
    agents::environment(&cfg.environments, env)
        .and_then(|e| parse_components(&e.components).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|t| !state.components.contains_key(&t.to_string()))
        .collect()
}

/// 所有 Environment 還沒安裝的 (`uran start` 顯示)
pub fn missing_names(home: &home::Home, cfg: &Config) -> Vec<String> {
    let have = installed(home);
    let mut out: Vec<String> = slots(cfg).into_iter().flat_map(|(_, list)| list).collect();
    out.retain(|t| !have.contains_key(t));
    out.sort();
    out.dedup();
    out
}

/// 使用中而且已安裝的 Playwright
fn browsers(cfg: &Config, state: &State) -> Vec<Component> {
    let mut out: Vec<Component> = Vec::new();
    for (_, list) in slots(cfg) {
        for t in parse_components(&list).unwrap_or_default() {
            if t.kind == ComponentKind::Playwright && state.components.contains_key(&t.to_string()) && !out.contains(&t)
            {
                out.push(t);
            }
        }
    }
    out
}

/// 使用中的 Playwright 裡最早安裝的時間 (過舊的提醒)
pub fn browser_ms(home: &home::Home, cfg: &Config) -> Option<i64> {
    let have = installed(home);
    slots(cfg)
        .iter()
        .flat_map(|(_, list)| list)
        .filter(|t| t.starts_with("playwright@"))
        .filter_map(|t| have.get(t).map(|i| i.installed_ms))
        .min()
}

// ---------------------------------------------------------------- 變更

/// 變更的選項
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// 已安裝的也重新查詢，有新的 digest 時更新
    pub update: bool,
    /// 放行建立未滿 [`MIN_AGE_DAYS`] 天的 image
    pub allow_recent: bool,
    /// 把 [`CRATES_DOMAINS`] 加進 Environment 的網域
    pub crates_io: bool,
}

/// [`set_components`] 的失敗。`retry`：與要求的內容無關 (鎖、設定、稽核暫時不能用)，之後再試可能成功
#[derive(Debug)]
pub struct Failure {
    pub why: Error,
    pub retry: bool,
}

impl From<Error> for Failure {
    fn from(why: Error) -> Self {
        Failure { why, retry: true }
    }
}

impl From<Failure> for Error {
    fn from(f: Failure) -> Self {
        f.why
    }
}

fn refused(why: Error) -> Failure {
    Failure { why, retry: false }
}

/// 變更一個 Environment 的元件：先安裝，全部成功才改設定，再寫進 volume (執行中的容器立即看到)。
/// `change` 由目前的清單算出新的；`gate` 在存檔前 (持有全域鎖) 再確認一次，回 `false` 時不變更。
/// `extra` 併入稽核。呼叫端不可持有全域鎖。回傳新的清單
pub fn set_components(
    ctx: &Context,
    env: &str,
    change: impl FnOnce(&[String]) -> Result<Vec<String>>,
    opts: Options,
    extra: Value,
    gate: impl FnOnce() -> Result<bool>,
) -> std::result::Result<Option<Vec<String>>, Failure> {
    let _lock = Lock::wait_at(&ctx.path(LOCK), "another component installation is running", 1800)?;
    let current = |cfg: &Config| {
        agents::environment(&cfg.environments, env)
            .map(|e| e.components.clone())
            .ok_or_else(|| refused(Error::new(format!("no environment {env}"))))
    };
    let before = current(&Config::load_readonly(&ctx.home)?)?;
    let components = change(&before).map_err(refused)?;
    let wanted = parse_components(&components).map_err(|e| refused(Error::new(e)))?;
    let mut state = load(&ctx.home)?;
    // 全部成功才記下：否則更新到一半失敗後，先完成的會在下次建立容器時換掉
    // `all` 為否時，設定裡原本就有、還沒安裝的由 [`watch`] 補裝：它失敗時不擋住其他變更
    let install = |state: &mut State, all: bool| -> std::result::Result<(), Failure> {
        let mut next = state.clone();
        for t in &wanted {
            let name = t.to_string();
            let (have, listed) = (next.components.contains_key(&name), before.contains(&name));
            if have && !opts.update || !have && listed && !all {
                continue;
            }
            services::require_services(ctx).map_err(|e| Error::new(format!("{} (run `uran start` first)", e.0)))?;
            let res = obtain(ctx, t, &next, opts.allow_recent, !have && listed);
            let mut event = json!({"component": t.to_string(), "ok": res.is_ok(), "allow_recent": opts.allow_recent});
            if let Ok(i) = &res {
                event["version"] = json!(i.version);
                event["digest"] = json!(i.digest);
            }
            audit(ctx, "env_component_install", event)?;
            next.components.insert(t.to_string(), res.map_err(refused)?);
        }
        *state = next;
        home::write_state(&ctx.home, STATE, state)?;
        Ok(())
    };
    install(&mut state, opts.update)?;

    let cfg = {
        let _settings = super::web::settings_lock(ctx).map_err(Error::new)?;
        let mut cfg = Config::load(&ctx.home)?;
        current(&cfg)?;
        if !gate()? {
            return Ok(None);
        }
        let mut e = agents::environment(&cfg.environments, env).cloned().unwrap_or_default();
        let old = e.clone();
        e.components = components.clone();
        if opts.crates_io {
            allow_crates(&mut e, &crate::assets::effective_allowlist(&cfg));
        }
        if e != old {
            let mut event = json!({
                "key": format!("environments.{env}.components"), "op": "set", "value": components,
                "crates_io": opts.crates_io,
                "loosening": components.iter().any(|t| !old.components.contains(t)) || e.domains != old.domains,
            });
            if let (Value::Object(m), Value::Object(x)) = (&mut event, extra) {
                m.extend(x);
            }
            audit(ctx, "settings_changed", event)?;
            let domains = e.domains != old.domains;
            cfg.environments.insert(env.to_string(), e);
            cfg.check()?;
            cfg.save(&ctx.home)?;
            crate::assets::write_build_dir(&ctx.home.build_dir(), &cfg, super::learn::portia_until(&ctx.home))?;
            if domains {
                super::envs::apply(&super::web::fresh(ctx, cfg.clone()))?;
            } else if crate::uplink::guests(&cfg).next().is_some() {
                // 有元件時，跟著這台的主機也要連得到安裝元件的網站
                services::apply(&super::web::fresh(ctx, cfg.clone()), crate::cli::Service::EgressHosts)?;
            }
        }
        cfg
    };

    // 更新時連沒變的也重寫：volume 被刪除時才會發現，並重新取得一次
    let missing = render(ctx, &cfg, &mut state, opts.update)?;
    home::write_state(&ctx.home, STATE, &state)?;
    if !missing.is_empty() {
        install(&mut state, true)?;
        let still = render(ctx, &cfg, &mut state, true)?;
        home::write_state(&ctx.home, STATE, &state)?;
        if !still.is_empty() {
            return Err(Error::new(
                "other environments use versions that are gone; run `uran env components <environment> update` for each",
            )
            .into());
        }
    }
    Ok(Some(components))
}

/// 稽核寫不進去就中止 (fail closed)
fn audit(ctx: &Context, event: &str, fields: Value) -> Result<()> {
    crate::audit::Audit::open_host(&ctx.home.root)
        .and_then(|a| a.try_record(event, fields))
        .map_err(|_| Error::new("the audit log cannot be written, so the change was refused"))
}

/// Environment 已可連 [`CRATES_DOMAINS`]
pub fn crates_allowed(cfg: &Config, e: &agents::EnvironmentConfig) -> bool {
    let have = crate::assets::environment_domains(cfg, e);
    CRATES_DOMAINS.iter().all(|d| have.iter().any(|x| x == d))
}

/// Environment 可連 crates.io：已在全域清單 (而且有繼承) 時不動
fn allow_crates(e: &mut agents::EnvironmentConfig, global: &[String]) {
    let have = e.effective_domains(global);
    for d in CRATES_DOMAINS {
        if !have.iter().any(|x| x == d) {
            // inherit 時自己的清單沒有作用：改為 append，並丟掉原本沒生效的項目 (不順便放行它們)
            if e.domains_mode == Inherit::Inherit {
                e.domains_mode = Inherit::Append;
                e.domains.clear();
            }
            e.domains.push(d.to_string());
        }
    }
}

// ---------------------------------------------------------------- 查詢

/// 以 env-tags 查詢 (只經 egress-components)
fn query(ctx: &Context, args: &[&str]) -> Result<String> {
    services::require_services(ctx).map_err(|e| Error::new(format!("{} (run `uran start` first)", e.0)))?;
    let _egress = Lock::wait_at(&ctx.path(EGRESS_LOCK), "another uran is using egress-components", 600)?;
    let mut cmd = ctx.engine()?.compose();
    cmd.args(["--profile", PROFILE, "run", "--rm", "-T", "env-tags"])
        .args(args);
    let out = run(&mut cmd, Input::Text(String::new()), STEP_TIMEOUT);
    remove_egress(ctx);
    let out = out?;
    match out.code {
        Some(0) => Ok(out.stdout),
        _ => Err(Error::new("cannot read the versions from the registry")),
    }
}

/// 官方 image 有的版本 (新到舊)；daemon 內 [`VERSIONS_TTL`] 之內用上次的
pub fn versions(ctx: &Context, kind: ComponentKind) -> Result<Vec<String>> {
    static CACHE: Mutex<BTreeMap<ComponentKind, (Instant, Vec<String>)>> = Mutex::new(BTreeMap::new());
    let cache = || CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, v)) = cache().get(&kind).filter(|(at, _)| at.elapsed() < VERSIONS_TTL) {
        return Ok(v.clone());
    }
    let v = parse_versions(&query(ctx, &["tags", kind.name()])?);
    cache().insert(kind, (Instant::now(), v.clone()));
    Ok(v)
}

/// 只留格式正確的 (輸出來自 registry，不可信)
fn parse_versions(out: &str) -> Vec<String> {
    out.lines()
        .filter(|l| valid_component_version(l))
        .take(2000)
        .map(str::to_string)
        .collect()
}

/// 有新 digest 的元件 (只提示，不安裝)
pub fn outdated(ctx: &Context, components: &[String]) -> Result<Vec<String>> {
    let have = installed(&ctx.home);
    let known: Vec<&str> = components
        .iter()
        .filter(|t| have.contains_key(*t))
        .map(String::as_str)
        .collect();
    if known.is_empty() {
        return Ok(Vec::new());
    }
    Ok(parse_outdated(&registry_digests(ctx, &known)?, &have))
}

fn registry_digests<S: AsRef<str>>(ctx: &Context, components: &[S]) -> Result<String> {
    let mut args = vec!["digest"];
    args.extend(components.iter().map(AsRef::as_ref));
    query(ctx, &args)
}

fn parse_outdated(out: &str, have: &BTreeMap<String, Installed>) -> Vec<String> {
    compare(out, have, false)
}

/// registry 目前的 digest 就是已安裝的 (查不到的不算)
fn unchanged(out: &str, have: &BTreeMap<String, Installed>) -> Vec<String> {
    compare(out, have, true)
}

fn compare(out: &str, have: &BTreeMap<String, Installed>, same: bool) -> Vec<String> {
    out.lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(t, d)| valid_digest(d) && have.get(*t).is_some_and(|i| i.digests.iter().any(|x| x == d) == same))
        .map(|(t, _)| t.to_string())
        .collect()
}

// ---------------------------------------------------------------- CLI

/// `uran env components <名稱> …`
pub fn cli(ctx: &Context, env: &str, cmd: EnvComponentsCmd) -> Result<()> {
    let extra = || json!({"via": "cli"});
    let confirm = |yes: bool, what: &str| {
        if yes {
            Ok(())
        } else {
            Err(Error::new(format!("this {what}; add --yes to confirm")))
        }
    };
    match cmd {
        EnvComponentsCmd::List { check } => list(ctx, env, check),
        EnvComponentsCmd::Add {
            components,
            first,
            crates_io,
            allow_recent,
            yes,
        } => {
            parse_components(&components).map_err(Error::new)?;
            let has_rust = components.iter().any(|t| t.starts_with("rust@"));
            if crates_io && !has_rust {
                return Err(Error::new("--crates-io goes with a rust version"));
            }
            confirm(
                yes,
                &format!(
                    "installs {} from the official images for every agent in {env}{}",
                    components.join(", "),
                    if crates_io {
                        ", and lets them reach crates.io"
                    } else {
                        ""
                    }
                ),
            )?;
            let opts = Options {
                allow_recent,
                crates_io,
                ..Default::default()
            };
            let new = set_components(
                ctx,
                env,
                |now| Ok(added(now, &components, first)),
                opts,
                extra(),
                || Ok(true),
            )?;
            println!("components of {env}: {}", new.unwrap_or_default().join(", "));
            if has_rust && !crates_io {
                println!(
                    "note: portia does not serve Cargo; to let {env} download crates, run this again with --crates-io"
                );
            }
            Ok(())
        }
        EnvComponentsCmd::Remove { components } => {
            let new = set_components(
                ctx,
                env,
                |now| removed(now, &components),
                Options::default(),
                extra(),
                || Ok(true),
            )?;
            let new = new.unwrap_or_default();
            println!(
                "components of {env}: {}",
                if new.is_empty() { "-".into() } else { new.join(", ") }
            );
            Ok(())
        }
        EnvComponentsCmd::Update { allow_recent, yes } => {
            confirm(
                yes,
                &format!(
                    "installs the current official images of the components of {env} (other environments with the same versions change too)"
                ),
            )?;
            let opts = Options {
                update: true,
                allow_recent,
                ..Default::default()
            };
            set_components(ctx, env, |now| Ok(now.to_vec()), opts, extra(), || Ok(true))?;
            list(ctx, env, false)
        }
    }
}

/// 加入 (已有的不重複)；`first`：排到最前面，成為預設版本
pub fn added(now: &[String], new: &[String], first: bool) -> Vec<String> {
    let rest = |a: &[String], b: &[String]| -> Vec<String> { a.iter().filter(|t| !b.contains(t)).cloned().collect() };
    if first {
        [new.to_vec(), rest(now, new)].concat()
    } else {
        [now.to_vec(), rest(new, now)].concat()
    }
}

fn removed(now: &[String], gone: &[String]) -> Result<Vec<String>> {
    if let Some(t) = gone.iter().find(|t| !now.contains(t)) {
        return Err(Error::new(format!("{} is not in the list", terminal_safe(t))));
    }
    Ok(now.iter().filter(|t| !gone.contains(t)).cloned().collect())
}

fn list(ctx: &Context, env: &str, check: bool) -> Result<()> {
    let cfg = Config::load_readonly(&ctx.home)?;
    let components = agents::environment(&cfg.environments, env)
        .ok_or_else(|| Error::new(format!("no environment {env}")))?
        .components
        .clone();
    if components.is_empty() {
        println!(
            "{env} uses the versions in the agent image; add others with `uran env components {env} add node@26 --yes`"
        );
        return Ok(());
    }
    let have = installed(&ctx.home);
    let old = if check { outdated(ctx, &components)? } else { Vec::new() };
    for t in &components {
        match have.get(t) {
            Some(i) => println!(
                "{t}: {} ({}){}",
                i.version,
                i.digest,
                if old.contains(t) { ", update available" } else { "" }
            ),
            None => println!(
                "{t}: not installed yet; uran installs it in the background, or run `uran env components {env} update --yes`"
            ),
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- daemon 的背景安裝

/// 一個 Environment 在背景的安裝 (daemon 的記憶體；重啟即忘記)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// 要變成的清單
    pub components: Vec<String>,
    /// 失敗的原因；進行中為 `None`
    pub error: Option<String>,
}

static JOBS: Mutex<BTreeMap<String, Job>> = Mutex::new(BTreeMap::new());

fn jobs() -> std::sync::MutexGuard<'static, BTreeMap<String, Job>> {
    JOBS.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn job(env: &str) -> Option<Job> {
    jobs().get(env).cloned()
}

#[cfg(test)]
pub fn record_for_tests(home: &home::Home, component: &str) {
    let mut state = load(home).unwrap();
    let new = Installed {
        version: "1.0.0".into(),
        digest: String::new(),
        digests: Vec::new(),
        key: String::new(),
        created_ms: 0,
        installed_ms: 0,
    };
    state.components.insert(component.into(), new);
    home::write_state(home, STATE, &state).unwrap();
}

#[cfg(test)]
pub fn fail_for_tests(env: &str, why: Option<&str>) {
    let mut all = jobs();
    all.remove(env);
    if let Some(why) = why {
        let job = Job {
            components: Vec::new(),
            error: Some(why.into()),
        };
        all.insert(env.into(), job);
    }
}

/// 開始一個背景安裝；這個 Environment 已有進行中的時為 `false`。成功後移除紀錄，失敗時留下原因
pub fn spawn(
    ctx: &Context,
    env: &str,
    components: Vec<String>,
    work: impl FnOnce(&Context) -> Result<()> + Send + 'static,
) -> bool {
    {
        let mut all = jobs();
        if all.get(env).is_some_and(|j| j.error.is_none()) {
            return false;
        }
        all.insert(
            env.to_string(),
            Job {
                components,
                error: None,
            },
        );
    }
    let fresh = super::web::fresh(ctx, (*ctx.applied()).clone());
    let env = env.to_string();
    std::thread::spawn(move || {
        // panic 時也要結束，否則這個 Environment 一直顯示進行中
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&fresh)))
            .unwrap_or_else(|_| Err(Error::new("the installation stopped unexpectedly")));
        match res {
            Ok(()) => {
                jobs().remove(&env);
            }
            Err(e) => {
                let why = terminal_safe(&e.0);
                dlog!("components of {env}: {why}");
                if let Some(j) = jobs().get_mut(&env) {
                    j.error = Some(why);
                }
            }
        }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const D1: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const D2: &str = "sha256:fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    fn component(s: &str) -> Component {
        Component::parse(s).unwrap()
    }

    fn inspect(repo: &str, digest: &str, env: &str) -> String {
        json!({"RepoDigests": [format!("{repo}@{digest}")], "Created": "2026-12-01T00:00:00Z",
               "Config": {"Env": ["PATH=/bin", env]}})
        .to_string()
    }

    fn inst(t: &str, version: &str, digest: &str) -> (String, Installed) {
        let t = component(t);
        let i = Image {
            digest: digest.into(),
            digests: vec![digest.into()],
            created_ms: 0,
            version: version.into(),
            arch: "amd64".into(),
        };
        (
            t.to_string(),
            Installed {
                version: version.into(),
                digest: digest.into(),
                digests: vec![digest.into()],
                key: key(&t, &i),
                created_ms: 0,
                installed_ms: 0,
            },
        )
    }

    #[test]
    fn images_come_from_fixed_repositories() {
        let of = |s: &str| {
            let t = component(s);
            let (r, tag) = image(&t);
            format!("{r}:{tag}")
        };
        assert_eq!(of("node@26"), "docker.io/library/node:26-bookworm-slim");
        assert_eq!(of("python@3.14"), "docker.io/library/python:3.14-slim-bookworm");
        assert_eq!(of("rust@1.100"), "docker.io/library/rust:1.100-slim-bookworm");
        assert_eq!(of("dotnet@10.0"), "mcr.microsoft.com/dotnet/sdk:10.0");
        assert_eq!(of("playwright@1.66.1"), "mcr.microsoft.com/playwright:v1.66.1-noble");
    }

    /// 只取涵蓋的完整版本，由新到舊最多 3 個
    #[test]
    fn short_versions_resolve_to_full_ones() {
        let list = ["1", "1.66", "1.66.1", "1.66.0", "1.6.2", "1.6.1", "1.6.0", "1.5.9"].map(String::from);
        let of = |s: &str| -> Vec<String> {
            full_versions(&component(s), &list)
                .iter()
                .map(ToString::to_string)
                .collect()
        };
        assert_eq!(
            of("playwright@1"),
            ["playwright@1.66.1", "playwright@1.66.0", "playwright@1.6.2"]
        );
        assert_eq!(of("dotnet@1.6"), ["dotnet@1.6.2", "dotnet@1.6.1", "dotnet@1.6.0"]);
        assert!(of("playwright@2").is_empty());
        // 版本來自 tag；digest 的檢查與其他的相同
        let t = component("playwright@1.66.1");
        let i = parse_inspect(&t, &inspect("mcr.microsoft.com/playwright", D1, "X=1")).unwrap();
        assert_eq!(key(&t, &i), "playwright/1.66.1-0123456789ab");
        assert!(parse_inspect(&t, &inspect("evil/playwright", D1, "X=1")).is_err());
        assert_eq!(library_dir("arm64"), Some("/usr/lib/aarch64-linux-gnu"));
        assert_eq!(library_dir("../x"), None);
    }

    /// 太新的版本退回前一個；退回的已經裝好時不再下載，使用者要求更新的說明原因
    #[test]
    fn a_too_recent_version_falls_back_without_downloading_again() {
        let run = |t: &str, have: &State, older: bool, all: &[&str], recent: &[&str]| {
            let mut got = Vec::new();
            let r = choose(
                &component(t),
                have,
                older,
                || Ok(all.iter().map(ToString::to_string).collect()),
                |c| {
                    got.push(c.version.clone());
                    Ok(if recent.contains(&c.version.as_str()) {
                        Err(Error::new(format!("{c} is too recent")))
                    } else {
                        Ok(inst("playwright@1", &c.version, D1).1)
                    })
                },
            );
            (r.map(|i| i.version).map_err(|e| e.0), got.join(" "))
        };
        let (none, all) = (State::default(), ["1.66.1", "1.66.0", "1.65.0"]);
        let ok = |v: &str| Ok::<_, String>(v.to_string());
        assert_eq!(
            run("playwright@1", &none, false, &all, &[]),
            (ok("1.66.1"), "1.66.1".into())
        );
        assert_eq!(
            run("playwright@1", &none, false, &all, &["1.66.1"]),
            (ok("1.66.0"), "1.66.1 1.66.0".into())
        );
        let have = State {
            components: [inst("playwright@1", "1.66.0", D1)].into(),
            ..Default::default()
        };
        let too_recent = Err("playwright@1.66.1 is too recent".to_string());
        assert_eq!(
            run("playwright@1", &have, false, &all, &["1.66.1"]),
            (too_recent, "1.66.1".into())
        );
        assert_eq!(
            run("playwright@1", &have, true, &all, &["1.66.1"]),
            (ok("1.66.0"), "1.66.1".into())
        );
        // 其他種類只有自動安裝才退回
        let (net, new) = (["10.0.102", "10.0.101"], ["10.0", "10.0.102"]);
        assert_eq!(
            run("dotnet@10.0", &none, true, &net, &new),
            (ok("10.0.101"), "10.0 10.0.102 10.0.101".into())
        );
        assert_eq!(
            run("dotnet@10.0", &none, false, &net, &new),
            (Err("dotnet@10.0 is too recent".into()), "10.0".into())
        );
    }

    #[test]
    fn missing_components_are_installed_and_rebuild_refreshes_the_browser() {
        let mut cfg = Config::default();
        for (name, slot, list) in [
            ("default", 0, vec!["dotnet@10.0", "playwright@1"]),
            ("web", 1, vec!["playwright@1", "node@26"]),
        ] {
            cfg.environments.insert(
                name.into(),
                agents::EnvironmentConfig {
                    slot,
                    components: list.into_iter().map(String::from).collect(),
                    ..Default::default()
                },
            );
        }
        let state = State {
            components: [
                inst("playwright@1", "1.66.1", D1),
                inst("node@26", "26.3.0", D2),
                inst("playwright@1.60", "1.60.0", D2),
            ]
            .into(),
            ..Default::default()
        };
        assert_eq!(missing(&cfg, &state, "default"), [component("dotnet@10.0")]);
        assert!(missing(&cfg, &state, "web").is_empty() && missing(&cfg, &state, "gone").is_empty());
        assert_eq!(browsers(&cfg, &state), [component("playwright@1")]);
        assert!(
            browsers(&cfg, &State::default()).is_empty(),
            "missing ones are not refreshed"
        );
        // 查不到、digest 不同的不算最新
        let same = |out: &str| unchanged(out, &state.components);
        assert_eq!(same(&format!("playwright@1 {D1}\nnode@26 {D1}\n")), ["playwright@1"]);
        assert!(same("").is_empty());

        let dir = tempfile::tempdir().unwrap();
        let home = home::Home::open_at(&dir.path().join("h")).unwrap();
        assert_eq!(browser_ms(&home, &cfg), None);
        assert_eq!(missing_names(&home, &cfg), ["dotnet@10.0", "node@26", "playwright@1"]);
        let mut state = state;
        // 沒有 Environment 使用的 (1.60) 不看
        for (t, ms) in [("playwright@1", 50), ("node@26", 10), ("playwright@1.60", 5)] {
            state.components.get_mut(t).unwrap().installed_ms = ms;
        }
        home::write_state(&home, STATE, &state).unwrap();
        assert_eq!(browser_ms(&home, &cfg), Some(50));
    }

    #[test]
    fn the_image_metadata_decides_digest_and_version() {
        let t = component("node@26");
        // Docker 與 Podman 的寫法
        for repo in ["node", "docker.io/library/node"] {
            let i = parse_inspect(&t, &inspect(repo, D1, "NODE_VERSION=26.3.0")).unwrap();
            assert_eq!((i.digest.as_str(), i.version.as_str()), (D1, "26.3.0"));
            assert_eq!(i.created_ms, 1_796_083_200_000);
            assert_eq!(key(&t, &i), "node/26.3.0-0123456789ab");
        }
        for bad in [
            // 別的 repository、不是 digest、版本不符或含其他字元
            inspect("evil/node", D1, "NODE_VERSION=26.3.0"),
            inspect("node", "sha256:0123", "NODE_VERSION=26.3.0"),
            inspect("node", &D1.to_uppercase(), "NODE_VERSION=26.3.0"),
            inspect("node", D1, "NODE_VERSION=22.3.0"),
            inspect("node", D1, "NODE_VERSION=260.0.0"),
            inspect("node", D1, "NODE_VERSION=26/../../x"),
            inspect("node", D1, "NODE_VERSION=26"),
            inspect("node", D1, "YARN_VERSION=26.3.0"),
            "{}".into(),
            "not json".into(),
        ] {
            assert!(parse_inspect(&t, &bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn recent_images_wait_three_days() {
        let t = component("node@26");
        let now = 1_000 * DAY_MS;
        assert!(check_age(&t, now - 3 * DAY_MS, now).is_ok());
        let e = check_age(&t, now - 3 * DAY_MS + 1, now).unwrap_err().0;
        assert!(e.contains("2 day(s) ago") && e.contains("--allow-recent"), "{e}");
        // 建立時間在未來：拒絕
        assert!(check_age(&t, now + DAY_MS, now).is_err());
    }

    #[test]
    fn versions_match_by_component() {
        assert!(covers("26", "26.3.0") && covers("26.3.0", "26.3.0") && covers("3.1", "3.1.4"));
        assert!(!covers("26", "260.0.0") && !covers("3.1", "3.14.0") && !covers("26.3.0", "26.3"));
    }

    #[test]
    fn the_rendered_list_keeps_the_order_and_skips_missing_versions() {
        let state = State {
            components: [inst("node@26", "26.3.0", D1), inst("node@22", "22.9.1", D2)].into(),
            ..Default::default()
        };
        let l = lines(&["node@26".into(), "rust@1.100".into(), "node@22".into()], &state);
        assert_eq!(
            l,
            "node 26 26.3.0 node/26.3.0-0123456789ab\nnode 22 22.9.1 node/22.9.1-fedcba987654\n"
        );
        assert_eq!(lines(&["node@26;id".into()], &state), "");
    }

    #[test]
    fn registry_output_is_filtered() {
        assert_eq!(parse_versions("26\n26.3.0\n$(id)\n\n../x\nlatest\n"), ["26", "26.3.0"]);
        let have: BTreeMap<_, _> = [inst("node@26", "26.3.0", D1), inst("node@22", "22.9.1", D2)].into();
        let out = format!("node@26 {D2}\nnode@22 {D2}\nrust@1 {D1}\nnode@26 sha256:zz\nnoise\n");
        assert_eq!(parse_outdated(&out, &have), ["node@26"]);
    }

    /// Podman 同時列出 index 與各架構的 digest，順序不定：任一個相同就是同一個 image，不算有更新
    #[test]
    fn any_listed_digest_identifies_the_image() {
        let t = component("rust@1.100.1");
        let raw = json!({"RepoDigests": [format!("rust@{D2}"), format!("docker.io/library/rust@{D1}"), format!("evil/rust@{D1}")],
            "Created": "2026-12-01T00:00:00Z", "Config": {"Env": ["RUST_VERSION=1.100.1"]}});
        let img = parse_inspect(&t, &raw.to_string()).unwrap();
        assert_eq!(img.digests, [D2, D1]);
        // 別的寫法裝過同一個 image：重用；不同種類、不同 digest 不算
        let state = State {
            components: [inst("rust@1.100", "1.100.1", D1)].into(),
            ..Default::default()
        };
        assert!(same_image(&t, &img, &state).is_some());
        assert!(same_image(&component("node@1.100.1"), &img, &state).is_none());
        let other = Image {
            digests: vec![D2.into()],
            ..img.clone()
        };
        assert!(same_image(&t, &other, &state).is_none());
        let mut have = state.components.clone();
        have.get_mut("rust@1.100").unwrap().digests = img.digests;
        for d in [D1, D2] {
            assert!(parse_outdated(&format!("rust@1.100 {d}\n"), &have).is_empty());
        }
        assert_eq!(parse_missing("missing a\nnoise\nmissing b\n"), ["a", "b"]);
    }

    #[test]
    fn adding_and_removing() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let now = s(&["node@26", "node@22"]);
        assert_eq!(
            added(&now, &s(&["rust@1.100", "node@26"]), false),
            s(&["node@26", "node@22", "rust@1.100"])
        );
        assert_eq!(added(&now, &s(&["node@22"]), true), s(&["node@22", "node@26"]));
        assert_eq!(removed(&now, &s(&["node@26"])).unwrap(), s(&["node@22"]));
        assert!(removed(&now, &s(&["node@2"])).is_err());
    }

    #[test]
    fn crates_domains_never_enable_dormant_entries() {
        let global = vec!["github.com".to_string()];
        let mut e = agents::EnvironmentConfig {
            // inherit 時這一項沒有生效：開放 crates.io 不可順便放行
            domains: vec!["dormant.example".into()],
            ..Default::default()
        };
        allow_crates(&mut e, &global);
        assert_eq!(e.domains_mode, Inherit::Append);
        assert_eq!(e.domains, CRATES_DOMAINS);
        // 重複加入不變；全域已有時不動
        let again = e.clone();
        allow_crates(&mut e, &global);
        assert_eq!(e, again);
        let mut e = agents::EnvironmentConfig::default();
        allow_crates(&mut e, &CRATES_DOMAINS.map(String::from));
        assert_eq!(e, agents::EnvironmentConfig::default());
    }

    fn finished(code: i32, stderr: &str) -> Finished {
        Finished {
            code: Some(code),
            stdout: String::new(),
            stderr: stderr.into(),
        }
    }

    /// Podman 5.0.1 的實際輸出：只留失敗的原因，色碼、compose 的進度與重複的指令都去掉
    #[test]
    fn a_failure_shows_the_real_reason() {
        let podman = "\x1b[4m>>>> Executing external compose provider \"/x/docker-compose\". Please refer to the documentation for details. <<<<\n\n\x1b[0m Container uran-env-store-run-1 Creating \n Container uran-env-store-run-1 Created \nmkdir: cannot create directory ‘/opt/env/t’: Permission denied\nmkdir: cannot create directory ‘/opt/env/g’: Permission denied\nError: executing /x/docker-compose -p uran run env-store begin node/1: exit status 1\n";
        assert_eq!(
            store_failed("begin", &finished(1, podman)).0,
            "env-store begin failed: mkdir: cannot create directory ‘/opt/env/t’: Permission denied; mkdir: cannot create directory ‘/opt/env/g’: Permission denied"
        );
        // 引擎本身的錯誤要留著，即使開頭像進度
        assert_eq!(
            reason(&finished(1, "Container x Error response from daemon: no such image\n")),
            "Container x Error response from daemon: no such image"
        );
        assert_eq!(
            reason(&finished(125, "\x1b[0m\n Container x Creating\n")),
            "exit status 125"
        );
        // 控制字元不留，長度有上限
        assert!(!reason(&finished(1, "a\x1b]0;title\x07b\x1b[2Jc")).contains(['\x1b', '\x07']));
        assert_eq!(reason(&finished(1, &"字".repeat(1000))).chars().count(), 300);
    }

    #[test]
    fn the_owner_is_fixed_once_and_only_when_podman_got_it_wrong() {
        // (Podman, 每次的結束碼) → (執行次數, 修正次數, 最後的結束碼)
        for (podman, codes, want) in [
            (true, vec![0], (1, 0, 0)),
            (true, vec![4, 0], (2, 1, 0)),
            (true, vec![4, 4], (2, 1, 4)),
            (true, vec![1], (1, 0, 1)),
            (true, vec![3], (1, 0, 3)),
            (false, vec![4], (1, 0, 4)),
        ] {
            let (mut runs, mut fixes) = (0, 0);
            let done = retry_owned(
                podman,
                || {
                    runs += 1;
                    Ok(finished(codes[runs - 1], ""))
                },
                || {
                    fixes += 1;
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!((runs, fixes, done.code), (want.0, want.1, Some(want.2)), "{codes:?}");
        }
        // 修正失敗時不再重試，回報修正的錯誤
        let mut runs = 0;
        let res = retry_owned(
            true,
            || {
                runs += 1;
                Ok(finished(4, ""))
            },
            || Err(Error::new("no")),
        );
        assert_eq!((res.err().unwrap().0.as_str(), runs), ("no", 1));
        // 參數都在 compose.yml：最後一個是服務名稱
        assert_eq!(OWNER_ARGS.last(), Some(&"env-owner"));
    }

    #[test]
    fn stderr_is_kept_with_the_output_and_exit_code() {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", "cat; echo why >&2; exit 4"]);
        let done = run(&mut cmd, Input::Text("in".into()), STEP_TIMEOUT).unwrap();
        assert_eq!(
            (done.code, done.stdout.as_str(), done.stderr.as_str()),
            (Some(4), "in", "why\n")
        );
        // 大量輸出不會卡住，只留開頭
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", "head -c 300000 /dev/zero | tr '\\0' '\\n' >&2"]);
        let done = run(&mut cmd, Input::Text(String::new()), STEP_TIMEOUT).unwrap();
        assert_eq!(done.stderr.len() as u64, MAX_STDERR);
    }

    #[test]
    fn containers_are_created_without_running_the_image() {
        let pinned = format!("docker.io/library/node@{D1}");
        let a = create_args(&pinned);
        assert_eq!(a[0], "create");
        assert!(a.windows(2).any(|w| w == ["--network", "none"]) && a.windows(2).any(|w| w == ["--pull", "never"]));
        // 名稱與選項在 compose run 的服務之前，之後只有固定的參數
        let r = rust_args();
        let at = r.iter().position(|x| *x == "env-rust").unwrap();
        assert_eq!(&r[at + 1..], ["rustup", "component", "add", "clippy", "rustfmt"]);
        assert_eq!(
            store_args(&["begin", "node/26.3.0-0"])[5..],
            ["env-store", "begin", "node/26.3.0-0"]
        );
    }
}

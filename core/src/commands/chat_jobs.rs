//! 對話的背景工作 (`chats.jobs`，`docs/web/chats.md`「背景工作」)：回合留在背景的指令，與 Agent 用 `uran-bg` 啟動的程式。
//!
//! 在 Environment 容器內執行固定的 script 讀 `/proc`，由上下層關係與環境變數歸屬。容器的輸出不可信：
//! 嚴格解析、遮蔽、截短，只用於顯示。停止前重新讀一次，名稱、pid 與開始時間都相同才停。

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use uran_web_proto::Username;
use uran_web_proto::chats::{
    ChatById, ChatJob, ChatJobLog, ChatJobRead, ChatJobStop, ChatJobs, JobName, MAX_JOB_LINES,
};
use uran_web_proto::wire::Id;

use super::monitor::SAFE_PATH;
use super::web::{Masker, OpResult, audit_first, internal, to_value};
use super::{Context, chat, services};
use crate::process;
use crate::tasks::Store;

/// 結果沿用的時間：同一個 Environment 的對話共用
const CACHE_TTL: Duration = Duration::from_secs(4);
/// 讀取的時間上限
const STEP: Duration = Duration::from_secs(6);
/// 停止的時間上限 (容器內最多等 5 秒才 KILL)
const STOP_STEP: Duration = Duration::from_secs(10);
/// 列出的背景工作與指令長度 (字元)
const MAX_JOBS: usize = 30;
const MAX_COMMAND: usize = 300;
/// 輸出最多顯示這麼多 (bytes，取最後的部分)
const MAX_LOG: usize = 64 * 1024;
/// 從容器讀多少 (bytes)：顏色與進度列去掉後仍放得滿 [`MAX_LOG`]
const READ_LOG: usize = 512 * 1024;
/// 指令列最多讀這麼多 (bytes，[`JOBS_SCRIPT`])
const MAX_ARGS: usize = 16384;
/// 不是由 Bash tool 啟動的 shell (hook、statusline) 通常很快結束：執行超過這麼久才列
const SETTLED: u64 = 10;
/// 停止後還在時最多再停幾次 (同名的程式可能不只一個 process group)
const STOP_ROUNDS: usize = 2;
const URAN_BG: &str = "/usr/local/bin/uran-bg";

const GONE: &str = "the background job has already ended";
const UNREADABLE: &str = "cannot read the background jobs";

/// 固定的程式 (沒有外部輸入)，一行一筆：`K <CLK_TCK>`、`U <uptime>`、`S <stat>`、`C <pid> <指令列>`、
/// `B <pid> <URAN_BG> <URAN_AGENT>` (只有這兩個變數，不輸出整個 environ)
const JOBS_SCRIPT: &str = r#"PATH=/usr/bin:/bin; export PATH
echo "K $(getconf CLK_TCK)"
read -r u _ < /proc/uptime; echo "U $u"
for d in /proc/[0-9]*; do
read -r st 2>/dev/null < "$d/stat" || continue
printf 'S %s\n' "$st"
printf 'C %s %s\n' "${d#/proc/}" "$(head -c 16384 "$d/cmdline" 2>/dev/null | tr '\000\n\r' '   ')"
done
grep -lz '^URAN_BG=.' /proc/[0-9]*/environ 2>/dev/null | while IFS= read -r f; do
v() { tr '\n\000' ' \n' < "$f" 2>/dev/null | grep -m1 "^$1=" | cut -d= -f2- | head -c 64; }
p=${f#/proc/}; printf 'B %s %s %s\n' "${p%/environ}" "$(v URAN_BG)" "$(v URAN_AGENT)"
done"#;

/// `uran-bg logs <$1> <$2>` 的最後 `$3` bytes：一行可以很長，行數限制不了大小
const LOG_SCRIPT: &str = r#"/usr/local/bin/uran-bg logs "$1" "$2" | tail -c "$3""#;

/// 停止 pid `$1`、開始時間 `$2` 的程序與它的 process group (claude 以新的 group 啟動每個指令)：TERM，5 秒後 KILL。
/// 開始時間不符 (已結束，pid 給了別的程序) 時以 3 結束
const STOP_SCRIPT: &str = r#"PATH=/usr/bin:/bin; export PATH
read -r s 2>/dev/null < "/proc/$1/stat" || exit 3
pid=$1; start=$2
set -- ${s##*) }
[ "${20}" = "$start" ] || exit 3
t=$pid; [ "$3" = "$pid" ] && t=-$pid
kill -s TERM -- "$t" 2>/dev/null || exit 3
i=0
while [ $i -lt 10 ]; do
kill -s 0 -- "$t" 2>/dev/null || exit 0
sleep 0.5; i=$((i + 1))
done
kill -s KILL -- "$t" 2>/dev/null
exit 0"#;

// ---------------------------------------------------------------- 解析 (純函式)

#[derive(Debug, Clone, PartialEq)]
struct Proc {
    ppid: u64,
    group: u64,
    start: u64,
    args: String,
}

#[derive(Debug, Default)]
struct Snapshot {
    clk: u64,
    uptime: f64,
    /// zombie 不列
    procs: BTreeMap<u64, Proc>,
    /// pid → `uran-bg` 的名稱、Agent
    started: BTreeMap<u64, (JobName, String)>,
    /// 讀取前後在等結果的前景指令：(session, 指令)
    waiting: Vec<(String, String)>,
}

/// `/proc/<pid>/stat`：指令名稱可含空白與括號，以最後一個 `)` 之後的欄位為準
fn parse_stat(line: &str) -> Option<(u64, Proc)> {
    let (head, rest) = line.rsplit_once(')')?;
    let pid = head.split_once(" (")?.0.trim().parse().ok()?;
    let f: Vec<&str> = rest.split_whitespace().collect();
    let n = |i: usize| f.get(i)?.parse::<u64>().ok();
    let p = Proc {
        ppid: n(1)?,
        group: n(2)?,
        start: n(19)?,
        args: String::new(),
    };
    (f[0] != "Z").then_some((pid, p))
}

fn parse(text: &str) -> Option<Snapshot> {
    let mut s = Snapshot::default();
    for line in text.lines() {
        let Some((tag, rest)) = line.split_once(' ') else {
            continue;
        };
        let keyed = || {
            let (pid, v) = rest.split_once(' ')?;
            Some((pid.parse::<u64>().ok()?, v.trim()))
        };
        match tag {
            "K" => s.clk = rest.trim().parse().ok()?,
            "U" => s.uptime = rest.trim().parse().ok().filter(|v: &f64| v.is_finite() && *v >= 0.0)?,
            "S" => s.procs.extend(parse_stat(rest)),
            "C" => {
                if let Some((pid, v)) = keyed()
                    && let Some(p) = s.procs.get_mut(&pid)
                {
                    p.args = v.to_string();
                }
            }
            "B" => {
                if let Some((pid, v)) = keyed()
                    && let Some((name, agent)) = v.split_once(' ')
                    && let Ok(name) = JobName::parse(name)
                {
                    s.started.insert(pid, (name, agent.to_string()));
                }
            }
            _ => {}
        }
    }
    (s.clk > 0 && !s.procs.is_empty()).then_some(s)
}

/// 比對前景指令用：Claude Code 可能在指令中加上 `< /dev/null`，兩邊都去掉
fn bare(command: &str) -> String {
    one_line(&command.replace("< /dev/null", " ").replace("</dev/null", " "))
}

/// `shell` 執行的是不是 `command`；太長而沒讀完的比對開頭
fn runs(shell: &str, command: &str) -> bool {
    let (shell, command) = (bare(shell), bare(command));
    shell == command || (shell.len() > MAX_ARGS / 2 && command.starts_with(&shell))
}

/// 合併空白：比對與顯示都用這個形式 (script 已把換行換成空白)
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Claude Code 的 Bash tool 執行的指令：它的 shell 是 `… && eval <加引號的指令> …`；不是這個形式時為 `None`
fn evaluated(args: &str) -> Option<String> {
    let rest = args.split_once(" && eval ")?.1;
    let mut out = String::new();
    let mut quote = None;
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => match chars.next()? {
                e @ ('"' | '\\' | '$' | '`' | '!') => out.push(e),
                e => out.extend(['\\', e]),
            },
            (Some(_), c) => out.push(c),
            (None, '\'' | '"') => quote = Some(c),
            (None, '\\') => out.push(chars.next()?),
            (None, c) if c.is_whitespace() => break,
            (None, c) => out.push(c),
        }
    }
    let out = one_line(&out);
    (!out.is_empty()).then_some(out)
}

/// 還沒遮蔽的 [`ChatJob`]
#[derive(Debug, Clone, PartialEq)]
struct Job {
    name: Option<JobName>,
    pid: u64,
    start: u64,
    command: String,
    seconds: u64,
}

/// 對話的背景工作：`turn` 是進行中的回合的 session，`agent` 的 `uran-bg` 都列
fn jobs(s: &Snapshot, agent: &str, turn: Option<&str>) -> Vec<Job> {
    let seconds = |start: u64| (s.uptime - start as f64 / s.clk as f64).max(0.0) as u64;
    let mut out = turn.map_or_else(Vec::new, |session| {
        let mut left = turn_jobs(s, session, &seconds);
        // 前景的指令也在 claude 之下：每個等待中的 Bash 呼叫扣掉一個最新的
        for (_, w) in s.waiting.iter().filter(|(of, _)| of == session) {
            let at = (0..left.len())
                .filter(|&i| runs(&left[i].command, w))
                .max_by_key(|&i| left[i].start);
            at.map(|i| left.remove(i));
        }
        left
    });
    let mut named: BTreeMap<&str, Job> = BTreeMap::new();
    for (pid, (name, owner)) in &s.started {
        let Some(p) = s.procs.get(pid).filter(|_| owner == agent) else {
            continue;
        };
        // 每個名稱一個 process group：以 leader 代表，它先結束時為最早的成員
        let rank = |pid: u64, start: u64| (s.procs.get(&pid).is_none_or(|p| p.group != pid), start, pid);
        if named
            .get(name.as_str())
            .is_none_or(|j| rank(*pid, p.start) < rank(j.pid, j.start))
        {
            let job = Job {
                name: Some(name.clone()),
                pid: *pid,
                start: p.start,
                command: one_line(&p.args),
                seconds: seconds(p.start),
            };
            named.insert(name.as_str(), job);
        }
    }
    out.extend(named.into_values());
    out.sort_by_key(|j| (j.start, j.pid));
    out.truncate(MAX_JOBS);
    out
}

/// `session` 的 claude 直接啟動的 shell。claude 直接啟動的 MCP、LSP server 不是背景工作
fn turn_jobs(s: &Snapshot, session: &str, seconds: &dyn Fn(u64) -> u64) -> Vec<Job> {
    let mark = format!(" --name [{} {session} ", chat::MARKER);
    let turn: BTreeSet<u64> = s
        .procs
        .iter()
        .filter(|(_, p)| p.args.contains(&mark))
        .map(|(pid, _)| *pid)
        .collect();
    s.procs
        .iter()
        .filter(|(pid, p)| turn.contains(&p.ppid) && !turn.contains(pid) && chat::is_shell(&p.args))
        .filter_map(|(pid, p)| {
            let (ran, seconds) = (evaluated(&p.args), seconds(p.start));
            (ran.is_some() || seconds >= SETTLED).then(|| Job {
                name: None,
                pid: *pid,
                start: p.start,
                command: ran.unwrap_or_else(|| one_line(&p.args)),
                seconds,
            })
        })
        .collect()
}

/// 去掉終端機的控制序列 (顏色、游標、標題) 與被 `\r` 蓋掉的部分 (進度列)
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                while chars
                    .next_if(|c| !('\u{40}'..='\u{7e}').contains(c) && *c != '\n')
                    .is_some()
                {}
            }
            Some(']') => while chars.next_if(|c| !matches!(c, '\u{7}' | '\u{1b}' | '\n')).is_some() {},
            _ => continue,
        }
        // 結束的字元；換行與下一個 ESC 不屬於這個序列
        chars.next_if(|c| !matches!(c, '\n' | '\u{1b}'));
    }
    let lines = out.split('\n').map(|l| {
        let l = l.trim_end_matches('\r');
        l.rsplit('\r').next().unwrap_or(l)
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// 第一個換行或 `\r` 之後；都沒有時去掉前 4 KiB
fn after_break(out: &[u8]) -> &[u8] {
    let at = out
        .iter()
        .position(|b| matches!(b, b'\n' | b'\r'))
        .map_or(4096, |i| i + 1);
    &out[at.min(out.len())..]
}

/// 最後 [`MAX_LOG`] 以內的完整幾行；第二個值是有沒有截斷。一行就超過時留它的最後一段
fn tail(text: &str) -> (&str, bool) {
    if text.len() <= MAX_LOG {
        return (text, false);
    }
    let from = (text.len() - MAX_LOG..text.len()).find(|&i| text.is_char_boundary(i));
    let cut = &text[from.unwrap_or(text.len())..];
    match cut.trim_end().find('\n') {
        Some(i) => (&cut[i + 1..], true),
        None => (cut, true),
    }
}

// ---------------------------------------------------------------- 容器

fn exec(ctx: &Context, env: &str) -> Result<Command, String> {
    let mut cmd = engine(ctx)?;
    cmd.args(["exec", "-e", SAFE_PATH, "-e"])
        .arg(format!("URAN_ENVIRONMENT={env}"))
        .arg(crate::agents::container(env));
    Ok(cmd)
}

fn engine(ctx: &Context) -> Result<Command, String> {
    #[cfg(test)]
    if let Some(p) = TEST_ENGINE.with_borrow(Clone::clone) {
        return Ok(Command::new(p));
    }
    Ok(ctx.engine().map_err(internal)?.cli())
}

#[cfg(test)]
thread_local! {
    /// 測試用的容器引擎
    static TEST_ENGINE: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

type Cached = (Instant, Option<Arc<Snapshot>>);
/// Environment → 最近一次的結果
static CACHE: Mutex<BTreeMap<String, Cached>> = Mutex::new(BTreeMap::new());

fn cache() -> std::sync::MutexGuard<'static, BTreeMap<String, Cached>> {
    CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

/// 容器現在的程序；容器沒有在執行時為 `None` (沒有背景工作)
fn read(ctx: &Context, env: &str) -> Result<Option<Arc<Snapshot>>, String> {
    // 讀取的期間可能有指令開始或結束：前後都記，不把前景的指令當成背景
    let mut waiting = chat::waiting_commands(env);
    let out = process::output_bytes_within(exec(ctx, env)?.args(["/bin/sh", "-c", JOBS_SCRIPT]), STEP);
    waiting.extend(chat::waiting_commands(env));
    let found = match out {
        Some(b) => {
            let mut s = parse(&String::from_utf8_lossy(&b)).ok_or(UNREADABLE)?;
            s.waiting = waiting.into_values().collect();
            Some(Arc::new(s))
        }
        None => {
            let running = services::running_services(ctx).map_err(internal)?;
            if running.contains(&crate::agents::service(env)) {
                return Err(UNREADABLE.into());
            }
            None
        }
    };
    cache().insert(env.to_string(), (Instant::now(), found.clone()));
    Ok(found)
}

/// (Environment、Agent 與背景工作)；`fresh`：不用先前的結果
fn found(ctx: &Context, id: &str, fresh: bool) -> Result<(String, Vec<Job>), String> {
    let c = Store::open(&ctx.home)
        .and_then(|s| s.chat(id))
        .map_err(internal)?
        .ok_or_else(|| format!("chat {id} does not exist"))?;
    let turn = chat::turn_session(id);
    let last = cache()
        .get(&c.environment)
        .filter(|(at, _)| !fresh && at.elapsed() < CACHE_TTL)
        .map(|(_, s)| s.clone());
    let snapshot = match last {
        Some(s) => s,
        None => read(ctx, &c.environment)?,
    };
    let list = snapshot.map_or_else(Vec::new, |s| jobs(&s, &c.agent, turn.as_deref()));
    Ok((c.environment, list))
}

// ---------------------------------------------------------------- op

/// `chats.jobs`
pub(super) fn list(ctx: &Context, mask: &Masker, a: &ChatById) -> OpResult {
    let (_, jobs) = found(ctx, a.id.as_str(), false)?;
    to_value(ChatJobs {
        jobs: jobs
            .into_iter()
            .filter_map(|j| {
                Some(ChatJob {
                    name: j.name,
                    pid: Id::new(j.pid).ok()?,
                    start: Id::new(j.start).ok()?,
                    command: mask.text(&j.command, MAX_COMMAND),
                    seconds: j.seconds,
                })
            })
            .collect(),
    })
}

/// `chats.job_log`：只讀這段對話列出的
pub(super) fn log(ctx: &Context, mask: &Masker, a: &ChatJobRead) -> OpResult {
    let (env, jobs) = found(ctx, a.id.as_str(), false)?;
    if !jobs.iter().any(|j| j.name.as_ref() == Some(&a.name)) {
        return Err(GONE.into());
    }
    // 一律讀最多行，遮蔽後才取要的幾行：跨行的秘密 (例如私鑰) 不會只剩後半而漏掉
    let mut cmd = exec(ctx, &env)?;
    cmd.args(["/bin/bash", "-o", "pipefail", "-c", LOG_SCRIPT, "bash", a.name.as_str()])
        .args([MAX_JOB_LINES.to_string(), READ_LOG.to_string()]);
    let out = process::output_bytes_within(&mut cmd, STEP).ok_or("cannot read the output of the background job")?;
    // 先遮蔽再截斷：秘密不會被切成兩半而漏掉。在容器內就截斷的，開頭不完整的一行不要
    let short = out.len() >= READ_LOG;
    let text = String::from_utf8_lossy(if short { after_break(&out) } else { &out });
    let text = mask.stored(&plain(&text));
    let (text, cut) = tail(&text);
    let total = text.lines().count();
    let skip = total.saturating_sub(a.lines as usize);
    to_value(ChatJobLog {
        text: text.lines().skip(skip).collect::<Vec<_>>().join("\n"),
        more: short || cut || skip > 0,
    })
}

/// `chats.job_stop`
pub(super) fn stop(ctx: &Context, mask: &Masker, actor: &Username, a: &ChatJobStop) -> OpResult {
    let (env, jobs) = found(ctx, a.id.as_str(), true)?;
    let job = jobs
        .iter()
        .find(|j| j.name == a.name && j.pid == a.pid.get() && j.start == a.start.get())
        .ok_or(GONE)?;
    audit_first(
        ctx,
        "chat",
        Some(actor),
        json!({"action": "job_stop", "chat": a.id, "name": a.name, "command": mask.text(&job.command, MAX_COMMAND)}),
    )?;
    if let Some(name) = &a.name {
        let mut cmd = exec(ctx, &env)?;
        process::finished_within(cmd.args([URAN_BG, "stop", name.as_str()]), STOP_STEP);
    }
    // 以現在的程序為準：指令成功不代表真的停了。同名的都停，含離開 `uran-bg` 的 process group 的
    let left = || -> Result<Option<Job>, String> {
        let same = |j: &Job| match &a.name {
            Some(_) => j.name == a.name,
            None => j.pid == job.pid && j.start == job.start,
        };
        Ok(found(ctx, a.id.as_str(), true)?.1.into_iter().find(same))
    };
    let mut rest = left()?;
    for _ in 0..STOP_ROUNDS {
        let Some(j) = rest else { break };
        let mut cmd = exec(ctx, &env)?;
        cmd.args(["/bin/sh", "-c", STOP_SCRIPT, "sh"])
            .args([j.pid.to_string(), j.start.to_string()]);
        process::finished_within(&mut cmd, STOP_STEP);
        rest = left()?;
    }
    if rest.is_some() {
        return Err("could not stop the background job".into());
    }
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &str = "0123456789abcdef";

    /// `pid ppid group start 指令` → [`JOBS_SCRIPT`] 的輸出
    fn output(rows: &[(u64, u64, u64, u64, &str)], started: &str) -> String {
        let mut out = "K 100\nU 100.5\n".to_string();
        for (pid, ppid, group, start, args) in rows {
            out += &format!(
                "S {pid} (a) b) S {ppid} {group} 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 {start} 0 0\nC {pid} {args}\n"
            );
        }
        out + started
    }

    fn brief(j: &[Job]) -> Vec<(Option<&str>, u64, &str, u64)> {
        j.iter()
            .map(|j| {
                (
                    j.name.as_ref().map(JobName::as_str),
                    j.pid,
                    j.command.as_str(),
                    j.seconds,
                )
            })
            .collect()
    }

    #[test]
    fn jobs_belong_to_the_turn_or_the_agent() {
        let claude = format!("claude -p --name [{} {S} main]", chat::MARKER);
        let other = format!("claude -p --name [{} fedcba9876543210 main]", chat::MARKER);
        let forged = format!("echo --name [{} {S} main]", chat::MARKER);
        let run = |c: &str| {
            format!("/bin/bash -c source /x 2>/dev/null || true && eval '{c}' < /dev/null && pwd -P >| /tmp/c ")
        };
        let (test, wait, theirs) = (run("npm test   -- --watch"), run("make"), run("other"));
        // 輸出經過遮蔽的：shell 與轉送輸出的子程序在遮蔽程序之下
        let masked = format!("/usr/bin/python3 -I /opt/uran/hooks/mask-secrets.py {wait} C.UTF-8");
        let text = output(
            &[
                (1, 0, 1, 1, "tini"),
                (10, 1, 10, 100, &format!("timeout 300m {claude}")),
                (11, 10, 10, 100, &claude),
                (12, 11, 12, 200, "node /opt/mcp.js"),
                (13, 11, 13, 5050, &test),
                (14, 13, 13, 5051, "npm test"),
                (15, 11, 15, 9000, &masked),
                (18, 15, 15, 9001, &masked),
                (19, 15, 15, 9002, &wait),
                (16, 11, 16, 10000, "/bin/sh -c /etc/hook"),
                (17, 11, 17, 300, "sh -c sleep 9"),
                (20, 1, 20, 100, &other),
                (21, 20, 21, 100, &theirs),
                (22, 21, 21, 100, &forged),
                // uran-bg：leader 30 與子程序；leader 已結束的 41；別的 Agent；不合格式的名稱
                (30, 1, 30, 50, "npm run dev"),
                (31, 30, 30, 60, "node vite"),
                (41, 1, 40, 70, "sleep 5"),
                (50, 1, 50, 80, "secret"),
                (51, 1, 51, 80, "bad"),
            ],
            "B 31 web main\nB 30 web main\nB 41 api main\nB 50 web reviewer\nB 51 ../x main\nB 99 gone main\nB 52 onlyname\njunk\n",
        );
        let with = |waiting: &[(&str, &str)]| {
            let mut s = parse(&text).unwrap();
            s.waiting = waiting.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
            s
        };
        let s = with(&[]);
        let bg = [(Some("web"), 30, "npm run dev", 100), (Some("api"), 41, "sleep 5", 99)];
        let old = (None, 17, "sh -c sleep 9", 97);
        let (npm, make) = ((None, 13, "npm test -- --watch", 50), (None, 15, "make", 10));
        // 沒有回合：只有 uran-bg；hook 剛開始的 shell 不列
        assert_eq!(brief(&jobs(&s, "main", None)), bg);
        assert_eq!(brief(&jobs(&s, "main", Some(S))), [bg[0], bg[1], old, npm, make]);
        // 等結果的是前景的指令 (比對時合併空白)
        assert_eq!(
            brief(&jobs(
                &with(&[(S, "make"), (S, "ls"), ("fedcba9876543210", "npm test -- --watch")]),
                "main",
                Some(S)
            )),
            [bg[0], bg[1], old, npm]
        );
        assert_eq!(
            brief(&jobs(
                &with(&[(S, "npm  test -- \n--watch < /dev/null")]),
                "main",
                Some(S)
            )),
            [bg[0], bg[1], old, make]
        );
        assert_eq!(brief(&jobs(&s, "reviewer", None)), [(Some("web"), 50, "secret", 99)]);
        assert!(jobs(&s, "ghost", Some("")).is_empty());
    }

    #[test]
    fn broken_output_is_not_an_empty_list() {
        for bad in [
            "",
            "K 100\n",
            "K 0\nU 1\nS 1 (a) S 0 1 0",
            "K x\n",
            "K 100\nU nan\n",
            "x",
        ] {
            assert!(parse(bad).is_none(), "{bad:?}");
        }
        // zombie 不列
        let z = output(&[(5, 1, 5, 1, "x")], "").replace(") S ", ") Z ");
        assert!(parse(&z).is_none());
    }

    #[test]
    fn the_command_is_read_from_the_shell() {
        for (args, want) in [
            ("bash -c a && eval 'npm test' < /dev/null && pwd", Some("npm test")),
            ("bash -c a && eval ls && pwd", Some("ls")),
            (
                r#"bash -c a && eval 'echo '"'"'a && eval b'"'"' c' \< /dev/null"#,
                Some("echo 'a && eval b' c"),
            ),
            (r#"bash -c a && eval "echo \"\$X\" \n" x"#, Some(r#"echo "$X" \n"#)),
            (r"bash -c a && eval a\ b c", Some("a b")),
            ("bash -c { 'eval' 'case x' ; }", None),
            ("bash -c a && eval ", None),
            ("sh -c sleep 9", None),
        ] {
            assert_eq!(evaluated(args).as_deref(), want, "{args}");
        }
    }

    #[test]
    fn foreground_commands_are_recognized() {
        let long = "x".repeat(MAX_ARGS);
        for (shell, command, same) in [
            ("a < /dev/null | b", "a | b", true),
            ("a | b", "a  |\nb", true),
            ("a", "a b", false),
            (&long[..MAX_ARGS - 100], long.as_str(), true),
        ] {
            assert_eq!(runs(shell, command), same, "{shell:.20}");
        }
    }

    #[test]
    fn output_is_plain_text() {
        for (raw, want) in [
            ("\u{1b}[1;32mready\u{1b}[0m in 4 ms", "ready in 4 ms"),
            ("\u{1b}]0;title\u{7}a\u{1b}]8;;http://x\u{1b}\\b", "ab"),
            ("10%\r50%\r100%\r\nnext\r\n", "100%\nnext\n"),
            ("cut \u{1b}[31\nkept", "cut \nkept"),
            ("end\u{1b}", "end"),
            ("中文", "中文"),
        ] {
            assert_eq!(plain(raw), want, "{raw:?}");
        }
        assert_eq!(tail("a\nb"), ("a\nb", false));
        let long = format!("{}\n{}\nlast", "x".repeat(MAX_LOG), "中".repeat(100));
        assert_eq!(tail(&long), (format!("{}\nlast", "中".repeat(100)).as_str(), true));
        for (out, want) in [("ab\ncd\n", "cd\n"), ("1%\r2%", "2%"), ("one line", "")] {
            assert_eq!(after_break(out.as_bytes()), want.as_bytes());
        }
        let one = "中".repeat(MAX_LOG);
        let (t, cut) = tail(&one);
        assert!(cut && t.len() <= MAX_LOG && t.len() > MAX_LOG - 4);
    }

    /// 真的程序與 `uran-bg`：容器引擎換成在本機執行的 script
    #[cfg(target_os = "linux")]
    mod real {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::process::CommandExt;

        use serde_json::Value;

        use super::*;

        const BG: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../runtime/agent/uran-bg.sh");

        struct Fake {
            tmp: tempfile::TempDir,
            ctx: Context,
            agent: String,
            env: String,
            chat: String,
        }

        /// 停掉測試留下的程式
        impl Drop for Fake {
            fn drop(&mut self) {
                for n in ["web", "api"] {
                    let _ = self.bg(&["stop", n]);
                }
            }
        }

        impl Fake {
            fn new() -> Self {
                let tmp = tempfile::tempdir().unwrap();
                let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
                let ctx = Context::for_test(home, crate::config::Config::default());
                let id = chat::new_uuid().unwrap();
                // 快取以 Environment 為單位：每個測試用自己的
                let (agent, env) = (format!("a{}", &id[..8]), format!("e{}", &id[..8]));
                Store::open(&ctx.home)
                    .unwrap()
                    .chat_create(&id, &agent, &env, "web", None, "hi")
                    .unwrap();
                let engine = tmp.path().join("engine");
                let script = format!(
                    "#!/bin/bash\n[ \"$1 $2 $4\" = 'exec -e -e' ] || exit 1\nLOG='{LOG_SCRIPT}'\nexport HOME='{}' \"$3\" \"$5\"\nshift 6\n[ \"$1\" = {URAN_BG} ] && {{ shift; exec bash '{BG}' \"$@\"; }}\n[ \"$5\" = \"$LOG\" ] && {{ shift 6; bash '{BG}' logs \"$1\" \"$2\" | tail -c \"$3\"; exit; }}\nexec \"$@\"\n",
                    tmp.path().display()
                );
                std::fs::write(&engine, script).unwrap();
                std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o700)).unwrap();
                TEST_ENGINE.set(Some(engine));
                Fake {
                    tmp,
                    ctx,
                    agent,
                    env,
                    chat: id,
                }
            }

            fn bg(&self, args: &[&str]) -> bool {
                self.bg_as(&self.agent, args)
            }

            fn bg_as(&self, agent: &str, args: &[&str]) -> bool {
                Command::new("bash")
                    .arg(BG)
                    .args(args)
                    .env("HOME", self.tmp.path())
                    .env("URAN_ENVIRONMENT", &self.env)
                    .env("URAN_AGENT", agent)
                    .current_dir(self.tmp.path())
                    .output()
                    .unwrap()
                    .status
                    .success()
            }

            fn call(&self, op: &str, mut args: Value) -> Value {
                args["id"] = json!(self.chat);
                cache().remove(&self.env);
                let line = json!({"id": 1, "op": op, "actor": "uran", "args": args}).to_string();
                let m = Masker::new(&["sekrit-value-123".to_string()]);
                let limiter = super::super::super::web::Limiter::default();
                serde_json::from_str(&super::super::super::web::handle(
                    &self.ctx,
                    &m,
                    &limiter,
                    line.as_bytes(),
                ))
                .unwrap()
            }

            fn jobs(&self) -> Vec<Value> {
                let v = self.call("chats.jobs", json!({}));
                assert_eq!(v["ok"], true, "{v}");
                v["result"]["jobs"].as_array().unwrap().clone()
            }
        }

        fn error(v: &Value) -> &str {
            assert_eq!(v["ok"], false, "{v}");
            v["error"].as_str().unwrap()
        }

        #[test]
        fn background_programs_are_listed_read_and_stopped() {
            let f = Fake::new();
            assert!(f.jobs().is_empty());
            let echo = "seq 30; printf '\\033[32msekrit-value-123\\033[0m 73656b7269742d76616c75652d313233\\n'; sleep 300 & wait";
            assert!(f.bg(&["start", "web", "--", "sh", "-c", echo]));
            assert!(f.bg_as("someone", &["start", "api", "--", "sleep", "300"]));
            let jobs = f.jobs();
            assert_eq!(jobs.len(), 1, "another agent's program is not listed: {jobs:?}");
            let job = &jobs[0];
            assert_eq!(job["name"], "web");
            let command = job["command"].as_str().unwrap();
            assert!(
                command.starts_with("sh -c seq 30;") && !command.contains("sekrit"),
                "{command}"
            );

            let log = |name: &str, lines: u64| f.call("chats.job_log", json!({"name": name, "lines": lines}));
            let v = log("web", 2);
            assert_eq!(v["result"]["text"].as_str().unwrap().lines().next(), Some("30"), "{v}");
            assert!(
                v["result"]["text"].as_str().unwrap().ends_with("\n[secret] [secret]"),
                "{v}"
            );
            assert_eq!(v["result"]["more"], true);
            assert_eq!(log("web", 500)["result"]["more"], false);
            assert_eq!(error(&log("api", 2)), GONE);

            // 名稱、pid、開始時間有一個不同就不停；別的 Agent 的也不停
            let (pid, start) = (job["pid"].as_u64().unwrap(), job["start"].as_u64().unwrap());
            for bad in [
                json!({"name": "web", "pid": pid, "start": start + 1}),
                json!({"name": "web", "pid": pid + 1, "start": start}),
                json!({"name": "api", "pid": pid, "start": start}),
                json!({"pid": pid, "start": start}),
                json!({"pid": std::process::id(), "start": start}),
            ] {
                assert_eq!(error(&f.call("chats.job_stop", bad.clone())), GONE, "{bad}");
            }
            assert_eq!(f.jobs().len(), 1);
            let v = f.call("chats.job_stop", json!({"name": "web", "pid": pid, "start": start}));
            assert_eq!(v["ok"], true, "{v}");
            assert!(f.jobs().is_empty());
            let dir = f.ctx.home.path(crate::audit::HOST_DIR);
            let audit: String = std::fs::read_dir(dir)
                .unwrap()
                .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
                .collect();
            assert_eq!(audit.matches("job_stop").count(), 1, "{audit}");
            assert!(!audit.contains("sekrit"), "{audit}");
            assert!(f.bg_as("someone", &["stop", "api"]));
        }

        /// 子程序離開 `uran-bg` 的 process group：一起停；一行超過讀取上限時仍看得到最後的部分
        #[test]
        fn detached_children_and_long_lines_are_handled() {
            let f = Fake::new();
            let run = "head -c 3000000 /dev/zero | tr '\\0' x; echo; echo end; setsid sleep 302 & sleep 303";
            assert!(f.bg(&["start", "web", "--", "sh", "-c", run]));
            let v = f.call("chats.job_log", json!({"name": "web", "lines": 10}));
            let text = v["result"]["text"].as_str().unwrap();
            assert!(text.ends_with("end") && text.len() <= MAX_LOG, "{}", text.len());
            assert_eq!(v["result"]["more"], true);
            let job = f.jobs().remove(0);
            let v = f.call(
                "chats.job_stop",
                json!({"name": "web", "pid": job["pid"], "start": job["start"]}),
            );
            assert_eq!(v["ok"], true, "{v}");
            assert!(f.jobs().is_empty());
        }

        /// 回合留下的指令：claude 之下的 shell 與它的子程序一起停；開始時間不同時不動
        #[test]
        fn commands_left_by_a_turn_are_stopped_with_their_children() {
            let f = Fake::new();
            let session = format!("{:016x}", std::process::id());
            let inner = "true && eval 'sleep 301; true' < /dev/null && pwd";
            let mut claude = Command::new("bash")
                .args(["-c", "setsid bash -c \"$0\" & wait", inner, "--name"])
                .arg(format!("[{} {session} main]", chat::MARKER))
                .process_group(0)
                .spawn()
                .unwrap();
            let read = || {
                let out = exec(&f.ctx, &f.env)
                    .unwrap()
                    .args(["/bin/sh", "-c", JOBS_SCRIPT])
                    .output()
                    .unwrap();
                let s = parse(&String::from_utf8_lossy(&out.stdout)).unwrap();
                jobs(&s, "main", Some(&session))
            };
            let begun = Instant::now();
            let job = loop {
                if let [j] = &read()[..] {
                    break j.clone();
                }
                assert!(begun.elapsed() < Duration::from_secs(20));
            };
            assert_eq!(job.command, "sleep 301; true");
            let stop = |start: u64| {
                let mut c = exec(&f.ctx, &f.env).unwrap();
                c.args([
                    "/bin/sh",
                    "-c",
                    STOP_SCRIPT,
                    "sh",
                    &job.pid.to_string(),
                    &start.to_string(),
                ]);
                c.status().unwrap().code()
            };
            assert_eq!(stop(job.start + 1), Some(3));
            assert_eq!(read().len(), 1);
            let group = || {
                let out = Command::new("ps").args(["-eo", "pgid=,stat="]).output().unwrap();
                String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .filter(|l| l.split_whitespace().next() == Some(&job.pid.to_string()) && !l.contains('Z'))
                    .count()
            };
            assert!(group() >= 2);
            assert_eq!(stop(job.start), Some(0));
            assert_eq!(group(), 0);
            assert_eq!(stop(job.start), Some(3), "already gone");
            claude.wait().unwrap();
        }

        /// 讀不到時是錯誤，不是「沒有背景工作」
        #[test]
        fn unreadable_is_an_error() {
            let f = Fake::new();
            std::fs::write(f.tmp.path().join("engine"), "#!/bin/sh\necho junk\n").unwrap();
            assert_eq!(error(&f.call("chats.jobs", json!({}))), UNREADABLE);
        }
    }
}

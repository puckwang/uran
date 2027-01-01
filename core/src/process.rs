//! 執行外部程式 (不經 shell)，失敗時回傳含指令名稱的錯誤。

use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crate::error::{Error, Result};
use crate::sanitize;

fn describe(cmd: &Command) -> String {
    let mut s = cmd.get_program().to_string_lossy().into_owned();
    for arg in cmd.get_args() {
        s.push(' ');
        s.push_str(&arg.to_string_lossy());
    }
    s
}

/// 繼承 stdio 執行，回傳 exit status。
pub fn status(cmd: &mut Command) -> Result<ExitStatus> {
    cmd.status()
        .map_err(|e| Error::io(format!("failed to run {}", describe(cmd)), e))
}

/// 繼承 stdio 執行，非 0 結束即為錯誤。
pub fn run(cmd: &mut Command) -> Result<()> {
    let st = status(cmd)?;
    if st.success() {
        Ok(())
    } else {
        Err(Error::new(format!("{} failed ({st})", describe(cmd))))
    }
}

/// 擷取 stdout (stderr 照常輸出)，非 0 結束即為錯誤。
pub fn output(cmd: &mut Command) -> Result<String> {
    let out = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| Error::io(format!("failed to run {}", describe(cmd)), e))?;
    if !out.status.success() {
        return Err(Error::new(format!("{} failed ({})", describe(cmd), out.status)));
    }
    String::from_utf8(out.stdout).map_err(|_| Error::new(format!("{}: non UTF-8 output", describe(cmd))))
}

/// 靜默執行，只回傳是否成功；程式不存在也視為失敗。
pub fn succeeds(cmd: &mut Command) -> bool {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// 對目前終端機執行 (`stty -echo` 等)：stdin 沿用本程序的 (stty 以 stdin 為操作對象，設成 /dev/null 會失敗)，
/// stdout、stderr 丟棄；只回傳是否成功。
pub fn succeeds_on_terminal(cmd: &mut Command) -> bool {
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// 有時間上限的執行 (stdin 關閉、stdout 丟棄、stderr 照常輸出)；逾時即終止並回報錯誤。
pub fn run_timeout(cmd: &mut Command, timeout: Duration) -> Result<()> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| Error::io(format!("failed to run {}", describe(cmd)), e))?;
    wait_timeout(&mut child, cmd, Instant::now(), timeout)
}

/// 同 [`output`] (stderr 照常輸出)，但有時間上限；逾時即終止並回報錯誤。
pub fn output_timeout(cmd: &mut Command, timeout: Duration) -> Result<String> {
    use std::io::Read;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| Error::io(format!("failed to run {}", describe(cmd)), e))?;
    let start = Instant::now();
    let (tx, rx) = std::sync::mpsc::channel();
    if let Some(mut stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let _ = tx.send(stdout.read_to_end(&mut out).map(|_| out));
        });
    }
    // 先讀完輸出 (超過 pipe 容量時子程序才不會卡住)；逾時由 [`wait_timeout`] 終止並回報
    let out = rx.recv_timeout(timeout);
    wait_timeout(&mut child, cmd, start, timeout)?;
    let out = out
        .map_err(|_| Error::new(format!("{}: no output", describe(cmd))))?
        .map_err(|e| Error::io(describe(cmd), e))?;
    String::from_utf8(out).map_err(|_| Error::new(format!("{}: non UTF-8 output", describe(cmd))))
}

/// 有時間上限的執行，stdin、stdout 接到指定的檔案；逾時即終止並回報錯誤。
/// stderr 不直接輸出 (可能含 agent 寫的文字)：失敗時清理過放進錯誤
pub fn run_files(cmd: &mut Command, stdin: Stdio, stdout: Stdio, timeout: Duration) -> Result<()> {
    use std::io::Read;
    const KEEP: u64 = 16 * 1024;
    let mut child = cmd
        .stdin(stdin)
        .stdout(stdout)
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::io(format!("failed to run {}", describe(cmd)), e))?;
    let (tx, rx) = std::sync::mpsc::channel();
    if let Some(mut err) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut said = Vec::new();
            let _ = err.by_ref().take(KEEP).read_to_end(&mut said);
            let _ = tx.send(said);
            // 其餘的讀掉，子程序才不會卡住
            let _ = std::io::copy(&mut err, &mut std::io::sink());
        });
    }
    wait_timeout(&mut child, cmd, Instant::now(), timeout).map_err(|e| {
        let said = rx.recv_timeout(Duration::from_secs(1)).unwrap_or_default();
        reason_of(&said).map_or(Error::new(e.0.clone()), |why| Error::new(format!("{}: {why}", e.0)))
    })
}

/// 同 [`run_files`]，stdin 為空；stdout 由這裡寫進 `out`，超過 `max` 位元組即為錯誤 (輸出來自容器，不能讓它寫滿硬碟)
pub fn run_capped(cmd: &mut Command, out: std::fs::File, max: u64, timeout: Duration) -> Result<()> {
    use std::io::Read;
    let (from, to) = std::io::pipe().map_err(|e| Error::io("pipe", e))?;
    let copier = std::thread::spawn(move || {
        let mut out = out;
        // 離開時關閉讀的一端：還在寫的子程序會失敗並結束
        std::io::copy(&mut from.take(max.saturating_add(1)), &mut out)
    });
    let ran = run_files(cmd, Stdio::null(), Stdio::from(to), timeout);
    // `cmd` 留著寫的一端，不關閉時 copier 等不到結束
    cmd.stdout(Stdio::null());
    let copied = copier.join().unwrap_or_else(|_| Err(std::io::ErrorKind::Other.into()));
    match copied {
        Ok(n) if n > max => Err(Error::new(format!("the output is larger than {max} bytes"))),
        Err(e) => Err(Error::io("write the output", e)),
        Ok(_) => ran,
    }
}

/// 等子程序結束 (從 `start` 起算)；非 0 結束即為錯誤，逾時即終止並回報錯誤。
fn wait_timeout(child: &mut std::process::Child, cmd: &Command, start: Instant, timeout: Duration) -> Result<()> {
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => return Ok(()),
            Ok(Some(st)) => return Err(Error::new(format!("{} failed ({st})", describe(cmd)))),
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::new(format!(
                    "{} timed out after {}s",
                    describe(cmd),
                    timeout.as_secs()
                )));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(Error::io(describe(cmd), e)),
        }
    }
}

/// 讀容器 (或其他不可信來源) 輸出的位元組上限 (預設)
pub const MAX_OUTPUT: usize = 2 * 1024 * 1024;

/// 有時間上限地擷取 stdout；失敗、逾時、超過 [`MAX_OUTPUT`] 或非 UTF-8 時為 `None`。
pub fn output_within(cmd: &mut Command, timeout: Duration) -> Option<String> {
    String::from_utf8(output_bytes_within(cmd, timeout)?).ok()
}

/// 同 [`output_within`]，但回傳位元組 (內容可能不是 UTF-8 時由呼叫端處理)；失敗、逾時或超過上限為 `None`。
pub fn output_bytes_within(cmd: &mut Command, timeout: Duration) -> Option<Vec<u8>> {
    capture(cmd, None, timeout, MAX_OUTPUT)
}

/// 有時間與位元組上限地擷取 stdout (stderr 丟棄)；`input` 寫入 stdin 後關閉 (`None` 時 stdin 為空)。
///
/// 子程序在自己的程序群組：逾時、讀到超過 `max` 位元組、或子程序結束後 stdout 仍未關閉
/// (孫程序持有 pipe) 時，終止整個程序群組並回傳 `None`，不會無限等待或無限累積輸出。
pub fn capture(cmd: &mut Command, input: Option<&[u8]>, timeout: Duration, max: usize) -> Option<Vec<u8>> {
    match capture_inner(cmd, input, timeout, max, false, Stream::Stdout).ok()? {
        (out, false) => Some(out),
        (_, true) => None,
    }
}

/// 同 [`capture`] (stdin 為空)，但輸出超過 `max` 時保留前 `max` 位元組並終止程序群組：回傳 (輸出, 是否截斷)。
/// 截斷時不看結束碼 (程序是被終止的)；失敗、逾時仍為 `None`
pub fn capture_head(cmd: &mut Command, timeout: Duration, max: usize) -> Option<(Vec<u8>, bool)> {
    capture_inner(cmd, None, timeout, max, true, Stream::Stdout).ok()
}

/// 同 [`capture`] (stdin 為空)，但擷取 stderr、丟棄 stdout (例如只讀容器 stderr 的 log)
pub fn capture_stderr(cmd: &mut Command, timeout: Duration, max: usize) -> Option<Vec<u8>> {
    match capture_inner(cmd, None, timeout, max, false, Stream::Stderr).ok()? {
        (out, false) => Some(out),
        (_, true) => None,
    }
}

/// 同 [`output_bytes_within`]，失敗時說明原因：指令的 stderr (最多 [`MAX_REASON`] 字元，一行)、結束碼或逾時
pub fn output_bytes_or_reason(cmd: &mut Command, timeout: Duration) -> std::result::Result<Vec<u8>, String> {
    capture_inner(cmd, None, timeout, MAX_OUTPUT, false, Stream::StdoutOrReason).map(|(out, _)| out)
}

/// 同 [`output_bytes_or_reason`]，`input` 寫入 stdin 後關閉，最多讀 `max` 位元組
pub fn ask(cmd: &mut Command, input: &[u8], timeout: Duration, max: usize) -> std::result::Result<Vec<u8>, String> {
    capture_inner(cmd, Some(input), timeout, max, false, Stream::StdoutOrReason).map(|(out, _)| out)
}

/// 同 [`output_bytes_or_reason`]，`input` 寫進 stdin (不出現在命令列與 `ps`)；輸出為 UTF-8 文字
pub fn feed(cmd: &mut Command, input: &str, timeout: Duration) -> std::result::Result<String, String> {
    let out = ask(cmd, input.as_bytes(), timeout, MAX_OUTPUT)?;
    String::from_utf8(out).map_err(|_| "non UTF-8 output".to_string())
}

/// [`output_bytes_or_reason`] 的原因的長度上限 (字元)
const MAX_REASON: usize = 300;

/// [`capture_inner`] 擷取哪個輸出
#[derive(Clone, Copy, PartialEq)]
enum Stream {
    /// stdout (stderr 丟棄)
    Stdout,
    /// stdout；失敗時的原因含 stderr
    StdoutOrReason,
    /// stderr (stdout 丟棄)
    Stderr,
}

/// 失敗的指令的 stderr：去掉控制字元、接成一行、截短；沒有輸出時為 `None`
fn reason_of(stderr: &[u8]) -> Option<String> {
    let text = sanitize::terminal_safe(&String::from_utf8_lossy(stderr));
    let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then(|| line.chars().take(MAX_REASON).collect())
}

fn capture_inner(
    cmd: &mut Command,
    input: Option<&[u8]>,
    timeout: Duration,
    max: usize,
    keep_head: bool,
    stream: Stream,
) -> std::result::Result<(Vec<u8>, bool), String> {
    use std::io::{Read, Write};
    use std::os::unix::process::CommandExt;
    let deadline = Instant::now() + timeout;
    let mut child = cmd
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(if stream == Stream::Stderr {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stderr(if stream == Stream::Stdout {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .process_group(0)
        .spawn()
        .map_err(|e| format!("could not run: {e}"))?;
    // 失敗的原因：另一個 thread 讀 stderr (只留開頭，其餘讀掉，子程序不會卡住)
    let (etx, erx) = std::sync::mpsc::channel();
    if stream == Stream::StdoutOrReason
        && let Some(mut e) = child.stderr.take()
    {
        std::thread::spawn(move || {
            let mut head = Vec::new();
            let _ = e.by_ref().take(4096).read_to_end(&mut head);
            let _ = etx.send(head);
            let _ = std::io::copy(&mut e, &mut std::io::sink());
        });
    }
    let timed_out = || format!("timed out after {}s", timeout.as_secs());
    let stream: Option<Box<dyn Read + Send>> = if stream == Stream::Stderr {
        child.stderr.take().map(|e| Box::new(e) as Box<dyn Read + Send>)
    } else {
        child.stdout.take().map(|o| Box::new(o) as Box<dyn Read + Send>)
    };
    let (Some(stdout), stdin) = (stream, child.stdin.take()) else {
        kill_group(&mut child);
        return Err("no output".into());
    };
    // 另一個 thread 讀 stdout (輸出超過 pipe 容量時子程序才不會卡住)，最多讀 max + 1 位元組
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let ok = stdout.take(max as u64 + 1).read_to_end(&mut out).is_ok();
        let _ = tx.send(ok.then_some(out));
    });
    if let (Some(data), Some(mut w)) = (input, stdin) {
        let data = data.to_vec();
        // 子程序不讀 stdin 時寫入會卡住：另一個 thread 寫，逾時後程序群組被終止，寫入跟著失敗
        std::thread::spawn(move || {
            let _ = w.write_all(&data);
        });
    }
    // 先等 stdout 關閉 (或超過上限、逾時)
    let mut out = match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(Some(out)) => out,
        Ok(None) => {
            kill_group(&mut child);
            return Err("could not read the output".into());
        }
        Err(_) => {
            kill_group(&mut child);
            return Err(timed_out());
        }
    };
    if out.len() > max {
        kill_group(&mut child);
        if !keep_head {
            return Err(format!("more than {max} bytes of output"));
        }
        out.truncate(max);
        return Ok((out, true));
    }
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => return Ok((out, false)),
            Ok(Some(st)) => {
                let said = erx.recv_timeout(Duration::from_secs(1)).ok();
                return Err(said.and_then(|e| reason_of(&e)).unwrap_or_else(|| st.to_string()));
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                kill_group(&mut child);
                return Err(timed_out());
            }
        }
    }
}

/// 終止子程序與它的程序群組 (子程序以 `process_group(0)` 啟動：群組 id 等於 pid)
fn kill_group(child: &mut std::process::Child) {
    let _ = Command::new("kill")
        .args(["-KILL", "--", &format!("-{}", child.id())])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
    let _ = child.wait();
}

/// 執行並把 stdout、stderr 經 [`sanitize::copy_terminal_safe`] 轉到自己的 stdout、stderr
/// (輸出來自容器，可能含終端機控制序列)；非 0 結束即為錯誤。
pub fn run_terminal_safe(cmd: &mut Command) -> Result<()> {
    run_terminal_safe_with(cmd, |w| Box::new(w))
}

/// 同 [`run_terminal_safe`]，stdout 清除後再經 `wrap` (例如把時間換成當地時間) 輸出。
pub fn run_terminal_safe_with(
    cmd: &mut Command,
    wrap: impl FnOnce(std::io::StdoutLock<'static>) -> Box<dyn std::io::Write> + Send + 'static,
) -> Result<()> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::io(format!("failed to run {}", describe(cmd)), e))?;
    let out = child.stdout.take().map(|r| {
        std::thread::spawn(move || {
            let mut w = wrap(std::io::stdout().lock());
            let res = sanitize::copy_terminal_safe(r, &mut w);
            let _ = w.flush();
            res
        })
    });
    let err = child
        .stderr
        .take()
        .map(|r| std::thread::spawn(move || sanitize::copy_terminal_safe(r, std::io::stderr().lock())));
    let st = child.wait().map_err(|e| Error::io(describe(cmd), e))?;
    for t in [out, err].into_iter().flatten() {
        let _ = t.join();
    }
    if st.success() {
        Ok(())
    } else {
        Err(Error::new(format!("{} failed ({st})", describe(cmd))))
    }
}

/// 有時間上限、靜默執行，不看結果：逾時時終止整個程序群組 (引擎沒有回應時呼叫端不會卡住)。回傳是否在時限內結束
pub fn finished_within(cmd: &mut Command, timeout: Duration) -> bool {
    use std::os::unix::process::CommandExt;
    let Ok(mut child) = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
    else {
        return false;
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                kill_group(&mut child);
                return false;
            }
        }
    }
}

/// 有時間上限、靜默執行，只回傳是否成功。
pub fn succeeds_within(cmd: &mut Command, timeout: Duration) -> bool {
    run_timeout(cmd.stderr(Stdio::null()), timeout).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 輸出剛好到上限可以；多一個位元組就停下子程序並失敗，檔案不會繼續變大。子程序失敗時說明原因
    #[test]
    fn captured_files_are_limited() {
        let t = tempfile::tempdir().unwrap();
        let at = t.path().join("out");
        let run = |script: &str| {
            let f = std::fs::File::create(&at).unwrap();
            run_capped(Command::new("sh").args(["-c", script]), f, 5, Duration::from_secs(20))
        };
        run("printf 12345").unwrap();
        assert_eq!(std::fs::read(&at).unwrap(), b"12345");
        assert!(run("printf 123456").unwrap_err().0.contains("larger than 5 bytes"));
        assert!(run("exec cat /dev/zero").unwrap_err().0.contains("larger than 5 bytes"));
        assert_eq!(std::fs::metadata(&at).unwrap().len(), 6);
        assert!(run("echo why >&2; exit 3").unwrap_err().0.contains("why"));
    }

    #[test]
    fn run_files_puts_stderr_in_the_error_without_control_characters() {
        let run = |script: &str| {
            let mut c = Command::new("sh");
            run_files(
                c.args(["-c", script]),
                Stdio::null(),
                Stdio::null(),
                Duration::from_secs(20),
            )
        };
        assert!(run("echo noise >&2").is_ok());
        let e = run("printf 'bad \\033[2Jname\\nmore' >&2; exit 3").unwrap_err().0;
        assert!(
            e.contains("bad") && e.contains("more") && !e.contains(['\u{1b}', '\n']),
            "{e}"
        );
        // 很長的 stderr 不會卡住
        assert!(
            run("head -c 1000000 /dev/zero | tr '\\0' x >&2; exit 1")
                .unwrap_err()
                .0
                .len()
                < 1000
        );
    }

    #[test]
    fn output_timeout_returns_the_output_or_an_error() {
        let sh =
            |script: &str, secs| output_timeout(Command::new("sh").args(["-c", script]), Duration::from_secs(secs));
        // 超過 pipe 容量的輸出也讀得完
        assert_eq!(sh("head -c 300000 /dev/zero | tr '\\0' x", 20).unwrap().len(), 300_000);
        assert!(sh("echo x; exit 3", 20).unwrap_err().0.contains("failed"));
        let start = Instant::now();
        assert!(sh("exec sleep 20", 1).unwrap_err().0.contains("timed out"));
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn capture_stderr_reads_only_stderr() {
        let t = Duration::from_secs(5);
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo out; echo err >&2"]);
        assert_eq!(capture_stderr(&mut cmd, t, 1024).as_deref(), Some(&b"err\n"[..]));
        // 失敗、逾時、超過上限為 None
        assert_eq!(
            capture_stderr(Command::new("sh").args(["-c", "echo x >&2; exit 1"]), t, 1024),
            None
        );
        assert_eq!(
            capture_stderr(Command::new("sleep").arg("5"), Duration::from_millis(100), 1024),
            None
        );
        assert_eq!(
            capture_stderr(Command::new("sh").args(["-c", "echo 0123456789 >&2"]), t, 4),
            None
        );
    }

    /// 失敗的原因：stderr (一行、去掉控制字元、截短)，沒有時為結束碼；逾時、執行不了各有說明
    #[test]
    fn failures_say_why() {
        let sh = |script: &str, ms| {
            output_bytes_or_reason(Command::new("sh").args(["-c", script]), Duration::from_millis(ms))
        };
        assert_eq!(sh("echo out; echo warn >&2", 5000).unwrap(), b"out\n");
        assert_eq!(
            sh("printf 'a\\033[31m\\n b' >&2; exit 1", 5000)
                .unwrap_err()
                .split(' ')
                .count(),
            2
        );
        let e = sh("printf 'x\\033y' >&2; exit 1", 5000).unwrap_err();
        assert!(!e.contains('\u{1b}'), "{e:?}");
        assert!(sh("exit 3", 5000).unwrap_err().contains("exit status: 3"));
        assert!(sh("exec sleep 5", 1000).unwrap_err().contains("timed out after 1s"));
        let long = sh("head -c 300000 /dev/zero | tr '\\0' x >&2; exit 1", 10000).unwrap_err();
        assert_eq!(long.len(), MAX_REASON);
        let missing = output_bytes_or_reason(&mut Command::new("/nonexistent-uran-test"), Duration::from_secs(1));
        assert!(missing.unwrap_err().starts_with("could not run"));
    }

    #[test]
    fn output_within_captures_fails_and_times_out() {
        let t = Duration::from_secs(5);
        assert_eq!(
            output_within(Command::new("echo").arg("true"), t).as_deref(),
            Some("true\n")
        );
        assert_eq!(output_within(&mut Command::new("false"), t), None);
        // 超過 pipe 容量的輸出不會卡住到逾時
        let big = output_within(Command::new("head").args(["-c", "1048576", "/dev/zero"]), t).unwrap();
        assert_eq!(big.len(), 1_048_576);
        assert_eq!(output_within(&mut Command::new("/nonexistent-uran-test"), t), None);
        let start = Instant::now();
        assert_eq!(
            output_within(Command::new("sleep").arg("30"), Duration::from_millis(300)),
            None
        );
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    /// 保留開頭：剛好上限不截斷 (看結束碼)；超過時留前 max 位元組並標示；無止盡的輸出也立即停止
    #[test]
    fn capture_head_keeps_the_beginning() {
        let t = Duration::from_secs(5);
        assert_eq!(
            capture_head(Command::new("head").args(["-c", "1000", "/dev/zero"]), t, 1000).map(|(o, c)| (o.len(), c)),
            Some((1000, false))
        );
        let (out, cut) = capture_head(Command::new("seq").arg("100000"), t, 10).unwrap();
        assert_eq!((out.as_slice(), cut), (&b"1\n2\n3\n4\n5\n"[..], true));
        let start = Instant::now();
        let (out, cut) = capture_head(Command::new("yes").arg("x"), Duration::from_secs(20), 4096).unwrap();
        assert_eq!((out.len(), cut), (4096, true));
        assert!(start.elapsed() < Duration::from_secs(10));
        assert_eq!(capture_head(&mut Command::new("false"), t, 10), None);
        assert_eq!(
            capture_head(Command::new("sleep").arg("30"), Duration::from_millis(300), 10),
            None
        );
    }

    #[test]
    fn capture_is_bounded_in_bytes_and_time() {
        let t = Duration::from_secs(5);
        // 剛好上限可以、多 1 byte 就拒絕 (不無限累積)
        let exact = capture(Command::new("head").args(["-c", "1000", "/dev/zero"]), None, t, 1000).unwrap();
        assert_eq!(exact.len(), 1000);
        assert_eq!(
            capture(Command::new("head").args(["-c", "1001", "/dev/zero"]), None, t, 1000),
            None
        );
        // 無止盡的輸出：讀到上限就終止，不等到逾時
        let start = Instant::now();
        assert_eq!(
            capture(Command::new("yes").arg("x"), None, Duration::from_secs(20), MAX_OUTPUT),
            None
        );
        assert!(start.elapsed() < Duration::from_secs(10));
        // 預設上限：超過 MAX_OUTPUT 的輸出為 None
        let over = format!("head -c {} /dev/zero", MAX_OUTPUT + 1);
        assert_eq!(output_bytes_within(Command::new("sh").args(["-c", &over]), t), None);
        // stdin 的內容送給子程序
        assert_eq!(
            capture(&mut Command::new("cat"), Some(b"abc\n"), t, 100).as_deref(),
            Some(&b"abc\n"[..])
        );
    }

    #[test]
    fn grandchildren_holding_the_pipe_do_not_block() {
        // 子程序結束、孫程序仍持有 stdout：逾時後終止整個程序群組並回 None (不無限等待)
        let start = Instant::now();
        let r = capture(
            Command::new("sh").args(["-c", "sleep 30 & echo done"]),
            None,
            Duration::from_millis(500),
            100,
        );
        assert_eq!(r, None);
        assert!(start.elapsed() < Duration::from_secs(5));
        // 子程序逾時時，孫程序也被終止 (群組內不留下會繼續寫入的程序)
        let dir = tempfile::tempdir().unwrap();
        let mark = dir.path().join("mark");
        let script = format!("(sleep 1; touch {}) & sleep 30", mark.display());
        assert_eq!(
            capture(
                Command::new("sh").args(["-c", &script]),
                None,
                Duration::from_millis(300),
                100
            ),
            None
        );
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!mark.exists(), "the grandchild was killed with the group");
    }

    #[test]
    fn terminal_safe_run_reports_status() {
        assert!(run_terminal_safe(Command::new("sh").args(["-c", "printf 'a\\033[2Jb\\n'"])).is_ok());
        assert!(run_terminal_safe(&mut Command::new("false")).is_err());
        assert!(run_terminal_safe(&mut Command::new("/nonexistent-uran-test")).is_err());
    }

    #[test]
    fn timeout_kills_the_child() {
        let start = Instant::now();
        let err = run_timeout(Command::new("sleep").arg("30"), Duration::from_millis(300)).unwrap_err();
        assert!(err.0.contains("timed out"), "{err}");
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(run_timeout(&mut Command::new("true"), Duration::from_secs(5)).is_ok());
        assert!(run_timeout(&mut Command::new("false"), Duration::from_secs(5)).is_err());
    }
}

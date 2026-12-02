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
    let start = Instant::now();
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
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(Error::io(describe(cmd), e)),
        }
    }
}

/// 有時間上限地擷取 stdout (輸出很短的指令用：結束後才讀取，超過 pipe 緩衝的輸出會卡住直到逾時)；
/// 失敗、逾時或非 UTF-8 時為 `None`。
pub fn output_within(cmd: &mut Command, timeout: Duration) -> Option<String> {
    use std::io::Read;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // 另一個 thread 同時讀 stdout：輸出超過 pipe 容量 (Linux 64 KiB、macOS 16 KiB) 時子程序才不會卡住
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        stdout.read_to_end(&mut out).ok().map(|_| out)
    });
    let start = Instant::now();
    let ok = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.success(),
            Err(_) => break false,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    // 子程序已結束 (或已被終止)：pipe 的寫入端關閉後 reader 一定會結束。孫程序仍持有 pipe 時不等它
    if !ok {
        return None;
    }
    String::from_utf8(reader.join().ok()??).ok()
}

/// 執行並把 stdout、stderr 經 [`sanitize::copy_terminal_safe`] 轉到自己的 stdout、stderr
/// (輸出來自容器，可能含終端機控制序列)；非 0 結束即為錯誤。
pub fn run_terminal_safe(cmd: &mut Command) -> Result<()> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::io(format!("failed to run {}", describe(cmd)), e))?;
    let out = child
        .stdout
        .take()
        .map(|r| std::thread::spawn(move || sanitize::copy_terminal_safe(r, std::io::stdout().lock())));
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

/// 有時間上限、靜默執行，只回傳是否成功。
pub fn succeeds_within(cmd: &mut Command, timeout: Duration) -> bool {
    run_timeout(cmd.stderr(Stdio::null()), timeout).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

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

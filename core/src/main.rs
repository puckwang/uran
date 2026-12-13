//! uran 進入點：解析參數、執行子指令；錯誤時 exit code 為 2。

use std::process::ExitCode;

use clap::Parser;
use uran::{cli, commands};

fn main() -> ExitCode {
    quiet_broken_pipe();
    let cli = cli::Cli::parse();
    if cli.utc {
        uran::time::set_display_utc();
    }
    // 輸出被關閉的 panic 照常 unwind (鎖、暫存檔等的 Drop 都會執行)，最後在這裡轉成 exit code
    let result = match std::panic::catch_unwind(|| commands::run(cli.command)) {
        Ok(r) => r,
        Err(payload) if is_broken_pipe(panic_message(payload.as_ref())) => return ExitCode::from(141),
        Err(payload) => std::panic::resume_unwind(payload),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            // 錯誤訊息可能含 agent 控制的路徑：清除終端機控制字元
            eprintln!("error: {}", uran::sanitize::terminal_safe(&e.to_string()));
            ExitCode::from(2)
        }
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("")
}

/// `println!`、`eprintln!` 寫入讀取端已關閉的 pipe 時的 panic
fn is_broken_pipe(msg: &str) -> bool {
    msg.starts_with("failed printing to std") && msg.contains("Broken pipe")
}

/// 讀取端提早關閉 (例：`uran status | grep -q`) 時 `println!` 會 panic：主執行緒不印 panic 訊息，
/// `main` 再以 exit code 141 (同被 SIGPIPE 終止) 結束。不恢復 SIGPIPE 的預設行為，以免 daemon 寫入斷線的
/// socket 時整個被終止
fn quiet_broken_pipe() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let main = std::thread::current().name() == Some("main");
        if !(main && is_broken_pipe(panic_message(info.payload()))) {
            default(info);
        }
    }));
}

//! uran 進入點：解析參數、執行子指令；錯誤時 exit code 為 2。

use std::process::ExitCode;

use clap::Parser;
use uran::{cli, commands};

fn main() -> ExitCode {
    let cli = cli::Cli::parse();
    if cli.utc {
        uran::time::set_display_utc();
    }
    match commands::run(cli.command) {
        Ok(code) => code,
        Err(e) => {
            // 錯誤訊息可能含 agent 控制的路徑：清除終端機控制字元
            eprintln!("error: {}", uran::sanitize::terminal_safe(&e.to_string()));
            ExitCode::from(2)
        }
    }
}

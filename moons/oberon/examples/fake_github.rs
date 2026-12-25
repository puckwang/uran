//! 跨程序整合測試用的假 GitHub (見 `support/github.rs`)。不進正式 image。
//!
//! ```text
//! fake_github --listen 127.0.0.1:0 --state <dir>
//! ```
//!
//! `<dir>/scenario.json`、`<dir>/repos/<owner>/<repo>.git`；啟動後第一行輸出 `listening <addr>`；`GET /__log` 為收到的請求。

use std::io::Write;
use std::path::PathBuf;

#[path = "support/github.rs"]
mod github;
#[allow(dead_code)]
#[path = "support/http.rs"]
mod http;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let dir = PathBuf::from(arg("--state").expect("--state <dir>"));
    let text = std::fs::read_to_string(dir.join("scenario.json")).expect("scenario.json");
    let scenario = serde_json::from_str(&text).expect("scenario.json is not JSON");
    let listen = arg("--listen").unwrap_or_else(|| "127.0.0.1:0".into());
    let (addr, _state) = github::start(&listen, dir, scenario);
    println!("listening {addr}");
    let _ = std::io::stdout().flush();
    loop {
        std::thread::park();
    }
}

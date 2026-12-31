//! umbriel：agent 容器內 dev server 的 HTTPS reverse proxy (docs/architecture.md)。
//!
//! 沒有網路。瀏覽器的連線與 dev server 的連線都由 core 以 `exec -i` 接進來；umbriel 只解開 TLS、檢查 Host、
//! 依名稱請 core 開到 dev server 的連線，再轉送 HTTP。
//!
//! 同一個 image 另有資料庫的轉接 ([`relay`]) 與其他主機的對外網路 ([`outbound`])，在各自的容器，只接內部網路。

pub mod control;
pub mod mux;
pub mod outbound;
pub mod page;
pub mod proxy;
pub mod relay;
pub mod server;

/// 三個 unix socket 的目錄 (容器的 tmpfs；只有 umbriel 自己可以進入)
pub const DEFAULT_DIR: &str = "/tmp/umbriel";
/// 與 core 的控制通道 (`umbriel control`)
pub const CONTROL_SOCKET: &str = "control.sock";
/// 瀏覽器的 TLS 連線 (`umbriel pipe`)
pub const TLS_SOCKET: &str = "tls.sock";
/// 到 dev server 的明文連線 (`umbriel attach <id>`)
pub const UPSTREAM_SOCKET: &str = "upstream.sock";

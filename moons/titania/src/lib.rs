//! Titania：uran 的 WebUI 伺服器 (容器內，`network_mode: none`)。
//!
//! - 瀏覽器的連線由 core daemon 監聽 `localhost` 後，以 `exec -i uran-titania /titania pipe` 轉送到這裡
//! - titania 負責 TLS、登入、session、CSRF、安全 header、前端靜態檔與前端 API
//! - 資料與操作一律經控制通道請 core 執行 op (core 再驗證一次)；titania 不碰主機上的資料，也不持有秘密
//!   (只有記憶體中的密碼雜湊與 TLS 私鑰)

pub mod api;
pub mod artifact;
pub mod base64;
pub mod checks;
pub mod control;
pub mod page;
pub mod random;
pub mod routes;
pub mod security;
pub mod server;
pub mod session;
pub mod stream;

/// 等待 core 回覆的上限
pub const CORE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
/// 控制通道的 unix socket (容器內 `/tmp` 為 tmpfs)
pub const DEFAULT_SOCKET: &str = "/tmp/titania/control.sock";
/// 前端靜態檔
pub const DEFAULT_WEB: &str = "/web";
/// HTTPS 的監聽位址 (只在容器內的 loopback；core 以 `titania pipe` 轉送)
pub const DEFAULT_LISTEN: &str = "127.0.0.1:8443";

//! prospero：Uran System 的稽核衛星。
//!
//! - collector：OpenTelemetry Collector (設定在 `config/`)，收 Claude Code OTel 事件與 Squid access log。
//! - 報表：讀 collector 與 Portia 的稽核檔，彙總本日、本週的 tool、指令、網站、套件。

pub mod records;
pub mod report;
pub mod source;
pub mod time;

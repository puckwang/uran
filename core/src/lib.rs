//! uran：Uran System 的 CLI，在主機上控制沙箱環境。
//!
//! 子指令見 `docs/cli/`；架構見 `docs/architecture.md`。
//! binary (`main.rs`) 只負責解析參數與輸出錯誤，邏輯都在這裡，整合測試也可直接呼叫。

pub mod agents;
mod approval_text;
pub mod assets;
pub mod audit;
pub mod backup;
pub mod claude;
pub mod cli;
pub mod commands;
pub mod config;
pub mod db_pair;
pub mod engine;
pub mod env_claude;
pub mod error;
pub mod features;
mod flow_edit;
pub mod github;
pub mod home;
pub mod hosts;
pub mod lock;
pub mod mask;
pub mod memory;
pub mod memory_merge;
pub mod migrations;
pub mod notices;
pub mod permits;
pub mod pricing;
pub mod process;
pub mod proposals;
pub mod quota;
pub mod registry;
pub mod repo_state;
pub mod sanitize;
pub mod sca;
mod secret_files;
pub mod secrets;
pub mod skill;
pub mod ssh;
pub(crate) mod static_scan;
pub mod tasks;
pub mod terms;
pub mod time;
pub mod tls;
pub mod tool_scan;
pub mod transcript;
pub mod trend;
pub mod uplink;
pub mod vault;
pub mod vm_files;

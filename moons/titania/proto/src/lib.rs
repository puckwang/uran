//! titania (WebUI) 與 uran core 共用的驗證規則與控制通道訊息。
//!
//! 兩邊各驗一次：titania 擋下壞資料並回錯誤給畫面，core 執行前再驗證 (titania 被攻破時的最後一道防線)。
//! 原則：不符就拒絕，不自動修正或刪除字元；不接受未知欄位與重複的 key；型別精確。

pub mod admin;
pub mod agents;
pub mod artifacts;
pub mod backup;
pub mod chats;
pub mod components;
pub mod confirmations;
pub mod dashboard;
pub mod db;
pub mod domain;
pub mod env_secret_files;
pub mod env_secrets;
pub mod flows;
pub mod gitlab;
pub mod gitlab_view;
pub mod json;
pub mod lobby;
pub mod mcp_servers;
pub mod memory;
pub mod permissions;
pub mod registry;
pub mod review;
pub mod reviews;
pub mod schedules;
pub mod settings;
pub mod ssh;
pub mod text;
pub mod tool_scan;
pub mod usage;
pub mod wire;

pub use components::{Component, ComponentKind, MAX_COMPONENTS, parse_components, valid_component_version};
pub use domain::{Ecosystem, exact_host, parse_domain, parse_package, split_port};
pub use text::{GitLabTitle, Invalid, Password, TaskBody, TaskTitle, Username, WebHost};

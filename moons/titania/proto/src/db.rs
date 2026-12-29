//! 兩台主機的 PostgreSQL 一主一備 (`docs/hosts.md`「資料庫」)。

use serde::{Deserialize, Serialize};

/// 一台的 PostgreSQL
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DbNodeView {
    /// 是主庫 (可以寫)
    pub primary: bool,
    /// 正在換成另一台的內容
    pub copying: bool,
    pub size: Option<u64>,
    /// 最後寫入的時間 (epoch ms)
    pub last_write: Option<i64>,
}

/// 可以當備庫的主機
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DbHostView {
    pub name: String,
    /// 它現在的資料，會被換掉
    pub size: Option<u64>,
    /// 不能當備庫的原因
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DbState {
    /// 沒有備庫
    Single,
    Ok,
    /// 沒有連上
    Offline,
    /// 正在複製整份
    Copying,
    /// 正在切換
    Working,
    /// 斷線時兩台都寫過，等你選一台
    Choose,
}

/// `db.pair`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DbPairView {
    pub enabled: bool,
    pub state: DbState,
    /// 另一台的名稱；沒有取名時為空字串
    pub peer: Option<String>,
    /// 由這台決定 (加入主機的那台)；否則只能在斷線時升為主庫
    pub decides: bool,
    pub here: DbNodeView,
    pub there: Option<DbNodeView>,
    /// 備庫落後的位元組數
    pub lag: Option<u64>,
    pub problem: Option<String>,
    pub hosts: Vec<DbHostView>,
}

/// `db.pair_act` 的動作；`Here` 是執行的這台
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DbDo {
    /// 讓 `host` 當備庫
    Standby,
    /// 不再複製
    Stop,
    /// 斷線時把這台升為主庫
    Promote,
    KeepHere,
    KeepThere,
    SwitchHere,
    SwitchThere,
}

/// `db.pair_act`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DbAct {
    pub action: DbDo,
    /// 另一台：畫面上看到的和現在的不同時拒絕
    pub host: Option<crate::agents::Name>,
}

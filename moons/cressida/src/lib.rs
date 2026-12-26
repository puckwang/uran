//! cressida：uran 的套件檢查 (SCA)。不持有 token；輸入 (lockfile) 與查到的資料都當成不可信。

pub mod db;
pub mod info;
pub mod license;
pub mod lockfile;
pub mod lookup;
pub mod scan;
pub mod scanner;

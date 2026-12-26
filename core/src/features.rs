//! 可開關的功能 (docs/configuration.md「功能」)：預設都關閉，開啟後才出現在 WebUI、才執行。
//!
//! 新增一項：在 [`crate::config::Config`] 加 `<名稱>.enabled`、在 [`Feature`] 加一項，並在前端的 `lib/features.ts` 登記。

use crate::config::Config;
use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    /// 流程
    Flows,
    /// 定期排程與盯 MR。Agent 的「稍後喚醒」屬於對話，不受影響
    Schedules,
    /// 對話大廳
    Lobby,
}

impl Feature {
    pub const ALL: [Feature; 3] = [Feature::Flows, Feature::Schedules, Feature::Lobby];

    /// 開關的設定鍵
    pub const fn key(self) -> &'static str {
        match self {
            Feature::Flows => "flows.enabled",
            Feature::Schedules => "schedules.enabled",
            Feature::Lobby => "lobby.enabled",
        }
    }

    pub fn on(self, cfg: &Config) -> bool {
        match self {
            Feature::Flows => cfg.flows.enabled,
            Feature::Schedules => cfg.schedules.enabled,
            Feature::Lobby => cfg.lobby.enabled,
        }
    }

    /// 沒開啟時拒絕
    pub fn require(self, cfg: &Config) -> Result<()> {
        if self.on(cfg) {
            return Ok(());
        }
        Err(Error::new(format!(
            "this feature is off ({key} = false); the user can turn it on in the WebUI under Settings > Features, or with \
             `uran config set {key} true --yes`",
            key = self.key()
        )))
    }
}

/// 從關閉變成開啟的功能
pub fn turned_on(old: &Config, new: &Config) -> bool {
    Feature::ALL.iter().any(|f| f.on(new) && !f.on(old))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_feature_is_off_until_its_own_key_turns_it_on() {
        let off = Config::default();
        for f in Feature::ALL {
            assert!(!f.on(&off));
            assert!(f.require(&off).unwrap_err().0.contains(f.key()));
            let section = f.key().split('.').next().unwrap();
            let on = Config::parse(&format!("[{section}]\nenabled = true")).unwrap();
            assert!(f.on(&on) && f.require(&on).is_ok());
            assert!(turned_on(&off, &on) && !turned_on(&on, &off) && !turned_on(&on, &on));
            for other in Feature::ALL.into_iter().filter(|o| *o != f) {
                assert!(!other.on(&on), "{} turns on {}", f.key(), other.key());
            }
        }
    }
}

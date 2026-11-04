//! 白名單決策。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// 只記錄，不擋
    #[default]
    Record,
    /// 不在白名單就拒絕
    Enforce,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Allow,
    Deny,
}

#[derive(Debug)]
pub struct Policy {
    mode: Mode,
    /// 已正規化的 pattern
    allow: Vec<String>,
    /// 學習模式的到期時間 (unix 秒)
    learn_until: Option<u64>,
}

/// 目前時間 (unix 秒)；時鐘早於 1970 時為 0 (學習模式視同已到期)。
pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Policy {
    pub fn new(mode: Mode, allow: Vec<String>) -> Self {
        Self {
            mode,
            allow,
            learn_until: None,
        }
    }

    pub fn with_learn_until(mut self, until: Option<u64>) -> Self {
        self.learn_until = until;
        self
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// `package` 須已正規化；`None` 代表無法辨識套件的請求。
    /// `is_index`：此請求確定不是套件檔，例如 service index，可不經白名單放行。
    /// 其餘無法辨識的請求記為 `unattributed-request`；enforce 模式下拒絕 (fail-closed)。
    /// 學習模式 (`now` 早於到期時間) 只放行可辨識的套件，無法辨識的請求仍拒絕。
    pub fn decide(&self, package: Option<&str>, is_index: bool, now: u64) -> (Decision, &'static str) {
        let Some(name) = package else {
            return match (is_index, self.mode) {
                (true, _) => (Decision::Allow, "not-package-scoped"),
                (false, Mode::Record) => (Decision::Allow, "unattributed-request"),
                (false, Mode::Enforce) => (Decision::Deny, "unattributed-request"),
            };
        };
        if self.allow.iter().any(|p| glob(p, name)) {
            return (Decision::Allow, "allowlisted");
        }
        match self.mode {
            Mode::Record => (Decision::Allow, "record-mode"),
            Mode::Enforce if self.learn_until.is_some_and(|until| now < until) => (Decision::Allow, "learn-mode"),
            Mode::Enforce => (Decision::Deny, "not-allowlisted"),
        }
    }
}

/// 只支援 `*` (任意長度字元) 的萬用字元比對。
pub fn glob(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == b'*')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_cases() {
        assert!(glob("react", "react"));
        assert!(!glob("react", "react-dom"));
        assert!(glob("react*", "react-dom"));
        assert!(glob("@company/*", "@company/ui"));
        assert!(!glob("@company/*", "@other/ui"));
        assert!(glob("microsoft.*", "microsoft.extensions.logging"));
        assert!(glob("*", "anything"));
        assert!(glob("a*b*c", "axxbyyc"));
        assert!(!glob("a*b*c", "axxbyy"));
    }

    #[test]
    fn decisions() {
        let rec = Policy::new(Mode::Record, vec!["lodash".into()]);
        assert_eq!(rec.decide(Some("lodash"), false, 0), (Decision::Allow, "allowlisted"));
        assert_eq!(rec.decide(Some("react"), false, 0), (Decision::Allow, "record-mode"));
        assert_eq!(rec.decide(None, true, 0), (Decision::Allow, "not-package-scoped"));
        assert_eq!(rec.decide(None, false, 0), (Decision::Allow, "unattributed-request"));

        let enf = Policy::new(Mode::Enforce, vec!["lodash".into()]);
        assert_eq!(enf.decide(Some("react"), false, 0), (Decision::Deny, "not-allowlisted"));
        assert_eq!(enf.decide(None, true, 0), (Decision::Allow, "not-package-scoped"));
        assert_eq!(enf.decide(None, false, 0), (Decision::Deny, "unattributed-request"));
    }

    #[test]
    fn learn_mode_expires_by_itself() {
        let p = Policy::new(Mode::Enforce, vec!["lodash".into()]).with_learn_until(Some(1000));
        // 到期前：不在白名單的套件只記錄
        assert_eq!(p.decide(Some("react"), false, 999), (Decision::Allow, "learn-mode"));
        assert_eq!(p.decide(Some("lodash"), false, 999), (Decision::Allow, "allowlisted"));
        // 無法辨識的請求即使在學習期間也拒絕
        assert_eq!(p.decide(None, false, 999), (Decision::Deny, "unattributed-request"));
        // 到期 (含剛好到期) 後恢復阻擋
        assert_eq!(
            p.decide(Some("react"), false, 1000),
            (Decision::Deny, "not-allowlisted")
        );
        assert_eq!(
            p.decide(Some("react"), false, u64::MAX),
            (Decision::Deny, "not-allowlisted")
        );
        // 時鐘異常 (now = 0) 不會延長；未設定學習時一律阻擋
        let none = Policy::new(Mode::Enforce, vec![]);
        assert_eq!(
            none.decide(Some("react"), false, 0),
            (Decision::Deny, "not-allowlisted")
        );
    }
}

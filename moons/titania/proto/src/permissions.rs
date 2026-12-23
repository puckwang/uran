//! 內建權限規則與動作的模式 (`docs/web/validation.md`「權限規則」)：參數的型別與長度。名稱是否存在、模式是否適用由 core 檢查。

use serde::{Deserialize, Deserializer, Serialize, de};

/// 一次最多改幾項 (多於內建的規則與動作的總數；core 有測試)
pub const MAX_PERMISSIONS: usize = 400;
const MAX_NAME: usize = 128;

/// 由嚴到寬
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionMode {
    Deny,
    Ask,
    Notify,
    Silent,
}

impl PermissionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionMode::Deny => "deny",
            PermissionMode::Ask => "ask",
            PermissionMode::Notify => "notify",
            PermissionMode::Silent => "silent",
        }
    }
}

/// 規則 (`Bash(curl*-d *)`) 或動作 (`package`) 的名稱：1..=128 個可見 ASCII 與空白
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct PermissionName(String);

impl PermissionName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for PermissionName {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if (1..=MAX_NAME).contains(&s.len()) && s.bytes().all(|b| b == b' ' || b.is_ascii_graphic()) {
            Ok(Self(s))
        } else {
            Err(de::Error::custom("invalid permission name"))
        }
    }
}

/// `permissions.set`：把幾項改成同一個模式；`mode` 為 `null` 時恢復預設
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PermissionsSet {
    #[serde(deserialize_with = "names")]
    pub names: Vec<PermissionName>,
    /// 必填 (漏填不當成恢復預設)
    #[serde(deserialize_with = "Option::deserialize")]
    pub mode: Option<PermissionMode>,
}

fn names<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<PermissionName>, D::Error> {
    let v = Vec::<PermissionName>::deserialize(d)?;
    let mut seen = std::collections::HashSet::new();
    if v.is_empty() || v.len() > MAX_PERMISSIONS || !v.iter().all(|n| seen.insert(n.as_str())) {
        return Err(de::Error::custom("list each permission once"));
    }
    Ok(v)
}

/// 一條規則或一個動作
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PermissionView {
    pub name: String,
    /// 分類：`action` (要核准的動作) 或規則的風險分類 (`high`、`upload` 等)
    pub kind: String,
    pub mode: PermissionMode,
    pub default: PermissionMode,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_are_strict() {
        let parse = |s: &str| serde_json::from_str::<PermissionsSet>(s);
        assert!(parse(r#"{"names":["Bash(curl*-d *)","package"],"mode":"notify"}"#).is_ok());
        assert_eq!(parse(r#"{"names":["package"],"mode":null}"#).unwrap().mode, None);
        let many = |n: usize| {
            let l: Vec<String> = (0..n).map(|i| format!("r{i}")).collect();
            serde_json::json!({"names": l, "mode": "ask"}).to_string()
        };
        assert!(parse(&many(MAX_PERMISSIONS)).is_ok());
        for bad in [
            r#"{"names":[],"mode":"ask"}"#.to_string(),
            r#"{"names":["a","a"],"mode":"ask"}"#.into(),
            r#"{"names":[""],"mode":"ask"}"#.into(),
            r#"{"names":["a\nb"],"mode":"ask"}"#.into(),
            r#"{"names":["a\u200bb"],"mode":"ask"}"#.into(),
            r#"{"names":"a","mode":"ask"}"#.into(),
            r#"{"names":["a"],"mode":"Ask"}"#.into(),
            r#"{"names":["a"],"mode":"allow"}"#.into(),
            r#"{"names":["a"],"mode":0}"#.into(),
            r#"{"names":["a"]}"#.into(),
            r#"{"names":["a"],"mode":"ask","yes":true}"#.into(),
            format!(r#"{{"names":["{}"],"mode":"ask"}}"#, "a".repeat(129)),
            many(MAX_PERMISSIONS + 1),
        ] {
            assert!(parse(&bad).is_err(), "{}", &bad[..bad.len().min(80)]);
        }
    }
}

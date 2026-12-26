//! 環境元件 (`environments.<名稱>.components`)：`<種類>@<版本>`，例如 `node@26`、`dotnet@10.0`。
//! core 與 WebUI 用同一份規則；版本只含數字與 `.`，會組進 image 的 tag 與 volume 的路徑

use serde::{Deserialize, Serialize};

/// 每個 Environment 的元件上限
pub const MAX_COMPONENTS: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ComponentKind {
    Node,
    Python,
    Rust,
    Dotnet,
    /// 官方 Playwright image 的 Chromium (與它需要的函式庫、字型)
    Playwright,
}

impl ComponentKind {
    pub const ALL: [ComponentKind; 5] = [
        ComponentKind::Node,
        ComponentKind::Python,
        ComponentKind::Rust,
        ComponentKind::Dotnet,
        ComponentKind::Playwright,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ComponentKind::Node => "node",
            ComponentKind::Python => "python",
            ComponentKind::Rust => "rust",
            ComponentKind::Dotnet => "dotnet",
            ComponentKind::Playwright => "playwright",
        }
    }

    pub fn parse(s: &str) -> Option<ComponentKind> {
        Self::ALL.into_iter().find(|k| k.name() == s)
    }
}

/// `<種類>@<版本>`
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Component {
    pub kind: ComponentKind,
    pub version: String,
}

impl Component {
    pub fn parse(s: &str) -> Result<Component, &'static str> {
        let (kind, version) = s.split_once('@').ok_or("write components as <kind>@<version>")?;
        Self::new(kind, version)
    }

    pub fn new(kind: &str, version: &str) -> Result<Component, &'static str> {
        let kind = ComponentKind::parse(kind).ok_or("the kind must be node, python, rust, dotnet or playwright")?;
        if !valid_component_version(version) {
            return Err("versions are one to three numbers separated by dots");
        }
        Ok(Component {
            kind,
            version: version.to_string(),
        })
    }
}

impl std::fmt::Display for Component {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}@{}", self.kind.name(), self.version)
    }
}

/// 一到三段數字 (每段最多 5 位、沒有多餘的 0)，以 `.` 分隔
pub fn valid_component_version(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() <= 3
        && parts.iter().all(|p| {
            (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()) && (*p == "0" || !p.starts_with('0'))
        })
}

/// `environments.<名稱>.components` 的每一項格式正確、不重複、不超過 [`MAX_COMPONENTS`]
pub fn parse_components<S: AsRef<str>>(list: &[S]) -> Result<Vec<Component>, String> {
    if list.len() > MAX_COMPONENTS {
        return Err(format!("at most {MAX_COMPONENTS} components"));
    }
    let mut out: Vec<Component> = Vec::new();
    for s in list {
        // 內容來自設定檔或瀏覽器：錯誤訊息以 `{:?}` 跳脫
        let t = Component::parse(s.as_ref()).map_err(|why| format!("invalid component {:?}: {why}", s.as_ref()))?;
        if out.contains(&t) {
            return Err(format!("{t} is listed twice"));
        }
        out.push(t);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_kinds_and_numeric_versions() {
        for ok in [
            "node@26",
            "python@3.14",
            "rust@1.100.1",
            "dotnet@10.0",
            "playwright@1",
            "node@0",
        ] {
            assert_eq!(Component::parse(ok).unwrap().to_string(), ok);
        }
        for bad in [
            "",
            "node",
            "node@",
            "@26",
            "Node@26",
            "ruby@3",
            "node@latest",
            "node@lts",
            "node@26-alpine",
            "node@26.",
            "node@.26",
            "node@26..1",
            "node@1.2.3.4",
            "node@026",
            "node@123456",
            "node@../../x",
            "node@26/../../etc",
            "node@26 ",
            " node@26",
            "node@26\n",
            "node@26@sha256:0",
            "node@２６",
            "node@26;id",
            "node@$(id)",
            "docker.io/evil/node@26",
            "node:26",
        ] {
            assert!(Component::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn lists_are_bounded_and_unique() {
        assert_eq!(parse_components(&["node@26", "node@22"]).unwrap().len(), 2);
        assert!(parse_components(&["node@26", "node@26"]).unwrap_err().contains("twice"));
        let many: Vec<String> = (0..=MAX_COMPONENTS).map(|i| format!("node@{i}")).collect();
        assert!(parse_components(&many).is_err());
        assert!(parse_components(&many[..MAX_COMPONENTS]).is_ok());
        assert!(!parse_components(&["node@\u{1b}[31m"]).unwrap_err().contains('\u{1b}'));
    }
}

//! Artifact 與專案網站 (`docs/web/artifacts.md`)：op 參數與結果。

use serde::{Deserialize, Deserializer, Serialize};

use crate::chats::ChatId;
use crate::text::Invalid;
use crate::wire::Id;

/// Artifact 專用的網域：不帶 uran 的 cookie，與 `web.hostname` 不同 site
pub const ARTIFACT_HOST: &str = "uran-artifact.localhost";
/// 一段的大小 (編碼前)
pub const ARTIFACT_PART: usize = 512 * 1024;
/// 畫面上最多回報幾個元素、每個名稱的字數
pub const MAX_ELEMENTS: usize = 1500;
pub const MAX_LABEL: usize = 120;
/// 網址 (port 與路徑) 的上限 (bytes)
const MAX_SITE: usize = 1024;

/// `chats.artifact`：Artifact `id` 第 `version` 版的第 `part` 段 (從 0)
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArtifactRead {
    pub id: ChatId,
    pub version: Id,
    #[serde(deserialize_with = "crate::chats::small")]
    pub part: u64,
}

/// 一段內容；`parts` 為 0 時已刪除
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArtifactPart {
    /// 標準 base64 (每段各自編碼)
    pub data: String,
    pub parts: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArtifactList {
    pub artifacts: Vec<ArtifactView>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArtifactView {
    pub id: String,
    pub title: String,
    /// 檔名
    pub name: String,
    pub kind: ArtifactKind,
    /// 由新到舊
    pub versions: Vec<ArtifactVersion>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArtifactVersion {
    pub version: u64,
    pub bytes: u64,
    pub created_ms: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ArtifactKind {
    Html,
    Svg,
    Markdown,
    Mermaid,
}

impl ArtifactKind {
    /// 依副檔名 (不分大小寫)；其他的不收
    pub fn of(name: &str) -> Option<Self> {
        match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
            "html" | "htm" => Some(Self::Html),
            "svg" => Some(Self::Svg),
            "md" | "markdown" => Some(Self::Markdown),
            "mmd" | "mermaid" => Some(Self::Mermaid),
            _ => None,
        }
    }
}

/// 容器內 `localhost` 的網址：`<port>[/路徑]`。只有可見的 ASCII (其他字元先做 percent-encoding)、沒有反斜線，
/// port 之後只能是結尾或 `/`，所以換不成別的主機
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct SiteUrl(String);

impl SiteUrl {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        let port = s.split('/').next().unwrap_or_default();
        let ok = s.len() <= MAX_SITE
            && !port.starts_with('0')
            && port.bytes().all(|b| b.is_ascii_digit())
            && port.parse::<u16>().is_ok()
            && s.bytes().all(|b| b.is_ascii_graphic() && b != b'\\');
        if ok {
            Ok(Self(s.to_string()))
        } else {
            Err(Invalid {
                field: "site",
                reason: "must be <port> or <port>/<path>",
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for SiteUrl {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        SiteUrl::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// `chats.browser_go`：專案網站換網址 (沒有 `site` 時重新載入目前的頁面)；`phone` 換寬度
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BrowserGo {
    pub id: ChatId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<SiteUrl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<bool>,
}

/// `chats.browser_elements`：畫面上的元素。`site` 為專案網站，否則是 Agent 的瀏覽器
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BrowserElements {
    pub id: ChatId,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub site: bool,
}

/// 元素的位置是頁面的 CSS 像素，`width`、`height` 是畫面的大小。名稱由頁面提供 (不可信)
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ElementList {
    pub width: u32,
    pub height: u32,
    pub elements: Vec<Element>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Element {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub label: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_urls_stay_on_localhost() {
        for ok in [
            "5173",
            "5173/",
            "80/a/b?c=1#d",
            "65535/%E8%A8%82",
            "3000//evil.example/x",
        ] {
            assert!(SiteUrl::parse(ok).is_ok(), "{ok}");
        }
        let long = format!("80/{}", "a".repeat(1024));
        for bad in [
            "",
            "/",
            "0",
            "080",
            "65536",
            "5173@evil.example/",
            "5173.evil.example",
            "5173:80",
            "+80",
            "5173?x",
            "5173#x",
            "５１７３",
            "5173/a b",
            "5173/\n",
            "5173/\\\\evil",
            "5173/訂單",
            "http://localhost:80",
            " 80",
            &long,
        ] {
            assert!(SiteUrl::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn kinds_come_from_the_extension() {
        assert_eq!(ArtifactKind::of("a.b.HTML"), Some(ArtifactKind::Html));
        assert_eq!(ArtifactKind::of("x.mmd"), Some(ArtifactKind::Mermaid));
        for bad in ["html", "a.js", "a.html.exe", "a.", "a.html "] {
            assert_eq!(ArtifactKind::of(bad), None, "{bad}");
        }
    }
}

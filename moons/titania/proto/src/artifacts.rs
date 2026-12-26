//! Artifact 與專案網站 (`docs/web/artifacts.md`)：op 參數與結果。

use serde::{Deserialize, Deserializer, Serialize};

use crate::chats::{ChatId, FilePath};
use crate::text::{Invalid, check_text};
use crate::wire::Id;

/// Artifact 專用的網域：不帶 uran 的 cookie，與 `web.hostname` 不同 site
pub const ARTIFACT_HOST: &str = "uran-artifact.localhost";
/// 一段的大小 (編碼前)
pub const ARTIFACT_PART: usize = 512 * 1024;
/// 畫面上最多回報幾個元素、每個名稱的字數
pub const MAX_ELEMENTS: usize = 1500;
pub const MAX_LABEL: usize = 120;
/// 網址 (port 與路徑) 的上限 (bytes)：`show_site` 的路徑最多 1000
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

/// `chats.artifacts`：一段對話的 (`id`)、一份 (`artifact`)，都沒有時為全部
#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArtifactQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<ChatId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ChatId>,
}

/// `chats.artifact_open`：存下對話中寫到的檔案現在的內容
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArtifactOpen {
    pub id: ChatId,
    pub path: FilePath,
}

/// `problem` 為打不開的原因 (`missing`、`kind`、`refused`、`large`、`text`、`many`、`full`、`failed`、`stopped`)，這時沒有編號
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArtifactOpened {
    pub id: String,
    pub version: u64,
    pub problem: Option<String>,
}

/// 送出的訊息是看著哪一份寫的，與選了哪一個 (都不選時沒有 `choice`)
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArtifactPick {
    pub id: ChatId,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "choice")]
    pub choice: Option<String>,
}

/// 一行，最多 80 個字元
fn choice<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let s = String::deserialize(d)?;
    if !(1..=80).contains(&s.chars().count()) {
        return Err(serde::de::Error::custom("choice: must be 1 to 80 characters"));
    }
    check_text("choice", &s, false).map_err(serde::de::Error::custom)?;
    Ok(Some(s))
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
    /// 還有更早的沒列出
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArtifactView {
    pub id: String,
    pub title: String,
    /// 檔名
    pub name: String,
    pub kind: ArtifactKind,
    /// 做出它的對話與 Agent；是 Thread 時 `main` 為主對話
    pub chat: String,
    pub chat_title: String,
    pub agent: String,
    pub main: Option<String>,
    pub updated_ms: i64,
    /// 要你選的；`waiting` 為還沒選，`answer` 為選了哪一個
    pub options: Vec<String>,
    pub recommended: Option<String>,
    pub waiting: bool,
    pub answer: Option<String>,
    /// 由新到舊；查全部時只有最新的一版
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
    /// 一張或好幾張圖片
    Image,
}

impl ArtifactKind {
    /// 依副檔名 (不分大小寫)；其他的不收
    pub fn of(name: &str) -> Option<Self> {
        match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
            "html" | "htm" => Some(Self::Html),
            "svg" => Some(Self::Svg),
            "md" | "markdown" => Some(Self::Markdown),
            "mmd" | "mermaid" => Some(Self::Mermaid),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" => Some(Self::Image),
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

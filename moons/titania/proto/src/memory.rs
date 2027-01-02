//! Agent 頁的「記憶」(`docs/web/screens.md`)：Claude Code 自己記的 `memory/*.md`。

use serde::{Deserialize, Deserializer, Serialize};

use crate::agents::{Document, MAX_DOCUMENT, Name, Sha256Hex};
use crate::text::{Invalid, is_hidden};
use crate::wire::Query;

/// 記憶檔的檔名：固定在那個 Agent 的記憶資料夾，不含路徑
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct NoteFile(String);

impl NoteFile {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        let bad = Invalid {
            field: "file",
            reason: "must be the name of a memory file",
        };
        // 檔名照磁碟上的樣子，不要求 NFC：和清單 (core 的 `memory::valid`) 相同
        if s.len() > 200
            || s.len() < 4
            || !s.ends_with(".md")
            || s.starts_with('.')
            || s.contains(['/', '\\'])
            || s.chars().any(is_hidden)
        {
            return Err(bad);
        }
        Ok(Self(s.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for NoteFile {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        NoteFile::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// `agents.memories`：`q` 比對檔名與內容 (不分大小寫)，空的列出全部
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemoryList {
    pub name: Name,
    pub q: Query,
}

/// `agents.memory`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemoryGet {
    pub name: Name,
    pub file: NoteFile,
}

/// `agents.memory_save`：只改已經有的檔案
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemorySave {
    pub name: Name,
    pub file: NoteFile,
    pub text: Document<MAX_DOCUMENT>,
    /// 讀到的內容的 SHA-256：之後被改過時拒絕
    pub base: Sha256Hex,
}

/// `agents.memory_delete`
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemoryDelete {
    pub name: Name,
    pub file: NoteFile,
    /// 清單或內容的 `sha256`
    pub base: Sha256Hex,
}

/// `agents.memories` 的結果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemoryNotes {
    pub files: Vec<MemoryNote>,
    /// 檔案太多，沒有全部列出
    pub more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemoryNote {
    pub file: String,
    /// front matter 的 `description`；沒有時為第一行文字
    pub about: String,
    pub bytes: u64,
    /// 讀不到內容時為 0
    pub lines: u64,
    pub modified_ms: i64,
    /// 顯示的內容 (遮蔽後) 的 SHA-256；讀不到內容時由大小與時間算出
    pub sha256: Sha256Hex,
    /// 讀得到內容；`false` 為超過 256 KiB、不是 UTF-8 等，只能刪除
    pub readable: bool,
    /// 找到關鍵字的前幾行
    pub hits: Vec<MemoryHit>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemoryHit {
    pub line: u64,
    pub text: String,
}

/// `agents.memory` 與 `agents.memory_save` 的結果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemoryText {
    pub text: String,
    pub sha256: Sha256Hex,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_memory_file_is_only_a_name() {
        for ok in ["MEMORY.md", "a.md", "使用者 偏好.md", "a..md", "cafe\u{301}.md"] {
            assert!(NoteFile::parse(ok).is_ok(), "{ok:?}");
        }
        let long = format!("{}.md", "a".repeat(198));
        for bad in [
            "",
            ".md",
            ".a.md",
            "a.MD",
            "a.txt",
            "a.md/",
            "../a.md",
            "b/a.md",
            "/a.md",
            "b\\a.md",
            "a\n.md",
            "a\0.md",
            "a\u{202e}.md",
            "a\u{200b}.md",
            "a.md ",
            "%2e%2e%2fa",
            &long,
        ] {
            assert!(NoteFile::parse(bad).is_err(), "{bad:?}");
        }
    }
}

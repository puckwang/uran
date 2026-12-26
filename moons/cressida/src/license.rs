//! 授權的分類：SPDX 運算式 (`OR` 取最寬、`AND` 取最嚴) 與自由文字

use serde::Serialize;

/// 由寬到嚴；比較大小即比較嚴格程度
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    Ok,
    /// LGPL、MPL 等：只約束改過的檔案或函式庫本身
    Weak,
    /// 沒寫、不認得，或限制用途的授權
    Unknown,
    Gpl,
    /// AGPL、SSPL：提供網路服務就要公開原始碼
    Agpl,
}

const OK: &[&str] = &[
    "0bsd",
    "afl-2.1",
    "afl-3.0",
    "apache-1.1",
    "apache-2.0",
    "artistic-2.0",
    "blueoak-1.0.0",
    "bsl-1.0",
    "bzip2-1.0.6",
    "cc-by-3.0",
    "cc-by-4.0",
    "cc0-1.0",
    "cdla-permissive-2.0",
    "cnri-python",
    "curl",
    "fsfap",
    "hpnd",
    "ijg",
    "isc",
    "libpng",
    "libpng-2.0",
    "mit",
    "mit-0",
    "mit-cmu",
    "ms-pl",
    "ncsa",
    "ntp",
    "ofl-1.1",
    "openssl",
    "postgresql",
    "psf-2.0",
    "python-2.0",
    "python-2.0.1",
    "tcl",
    "unicode-3.0",
    "unicode-dfs-2016",
    "unlicense",
    "upl-1.0",
    "w3c",
    "w3c-20150513",
    "wtfpl",
    "x11",
    "zlib",
    "zpl-2.1",
];
const WEAK: &[&str] = &[
    "lgpl-",
    "mpl-",
    "epl-",
    "cddl-",
    "cpl-",
    "ms-rl",
    "apsl-2.0",
    "artistic-1.0",
];
const GPL: &[&str] = &["gpl-", "eupl-", "osl-", "cc-by-sa-", "cecill-2", "rpl-", "sleepycat"];
const AGPL: &[&str] = &["agpl-", "sspl-"];
/// 運算式的巢狀深度：輸入不可信，遞迴要有上限
const MAX_DEPTH: usize = 16;

/// 單一 SPDX 識別字。不認得時是 `None`
fn id(raw: &str) -> Option<Class> {
    let s = raw.to_ascii_lowercase();
    let s = s.trim_end_matches('+');
    let starts = |list: &[&str]| list.iter().any(|p| s.starts_with(p));
    if starts(AGPL) || matches!(s, "agpl" | "agplv3" | "sspl") {
        Some(Class::Agpl)
    } else if starts(GPL) || matches!(s, "gpl" | "gplv2" | "gplv3") {
        Some(Class::Gpl)
    } else if starts(WEAK) || matches!(s, "lgpl" | "lgplv3" | "mpl") {
        Some(Class::Weak)
    } else if OK.contains(&s) || s == "bsd" || s.starts_with("bsd-") {
        Some(Class::Ok)
    } else {
        None
    }
}

struct Parser<'a> {
    tokens: Vec<&'a str>,
    at: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        let mut tokens = Vec::new();
        for word in text.split_whitespace() {
            let mut rest = word;
            while let Some(i) = rest.find(['(', ')', '/']) {
                if i > 0 {
                    tokens.push(&rest[..i]);
                }
                tokens.push(&rest[i..i + 1]);
                rest = &rest[i + 1..];
            }
            if !rest.is_empty() {
                tokens.push(rest);
            }
        }
        Self { tokens, at: 0 }
    }

    fn next_is(&mut self, words: &[&str]) -> bool {
        let hit = self
            .tokens
            .get(self.at)
            .is_some_and(|t| words.iter().any(|w| t.eq_ignore_ascii_case(w)));
        self.at += usize::from(hit);
        hit
    }

    fn any(&mut self, depth: usize) -> Option<Class> {
        let mut class = self.all(depth)?;
        // Cargo 的舊寫法 `MIT/Apache-2.0` 等於 `OR`
        while self.next_is(&["OR", "/"]) {
            class = class.min(self.all(depth)?);
        }
        Some(class)
    }

    fn all(&mut self, depth: usize) -> Option<Class> {
        let mut class = self.one(depth)?;
        while self.next_is(&["AND"]) {
            class = class.max(self.one(depth)?);
        }
        Some(class)
    }

    fn one(&mut self, depth: usize) -> Option<Class> {
        if depth >= MAX_DEPTH {
            return None;
        }
        if self.next_is(&["("]) {
            let class = self.any(depth + 1)?;
            return self.next_is(&[")"]).then_some(class);
        }
        let token = self.tokens.get(self.at)?;
        if ["(", ")", "/", "AND", "OR", "WITH"]
            .iter()
            .any(|w| token.eq_ignore_ascii_case(w))
        {
            return None;
        }
        self.at += 1;
        let class = id(token).unwrap_or(Class::Unknown);
        if self.next_is(&["WITH"]) {
            let exception = self.tokens.get(self.at)?.to_ascii_lowercase();
            self.at += 1;
            // 允許連結的例外 (Classpath、GCC runtime 等) 等同 LGPL；其他例外不放寬
            let linking = [
                "classpath-exception",
                "gcc-exception",
                "linking-exception",
                "llvm-exception",
            ];
            if class == Class::Gpl && linking.iter().any(|e| exception.contains(e)) {
                return Some(Class::Weak);
            }
        }
        Some(class)
    }
}

/// 自由文字：只認得出 GNU 系列與 SSPL，其餘算不明 (PyPI 的 classifier、舊套件的說明)
fn words(text: &str) -> Class {
    let t = text.to_ascii_lowercase();
    let has = |list: &[&str]| list.iter().any(|w| t.contains(w));
    let weak = [
        "lesser general public",
        "library general public",
        "lgpl",
        "mozilla public",
    ];
    // 去掉 LGPL 之後還有 GPL：兩種都有 (`LGPL-2.1, GPL-3.0`)，看較嚴的
    let rest = weak.iter().fold(t.clone(), |t, w| t.replace(w, ""));
    if has(&["affero", "agpl", "sspl", "server side public"]) {
        Class::Agpl
    } else if rest.contains("general public license") || rest.contains("gpl") {
        Class::Gpl
    } else if has(&weak) {
        Class::Weak
    } else if has(&["non-commercial", "noncommercial", "proprietary", "commercial"]) {
        Class::Unknown
    } else if has(&[
        "mit license",
        "apache license",
        "apache software",
        "bsd license",
        "isc license",
        "apache 2",
    ]) {
        Class::Ok
    } else {
        Class::Unknown
    }
}

/// 一個授權欄位
pub fn classify(text: &str) -> Class {
    let text = text.trim();
    let mut parser = Parser::new(text);
    let class = parser.any(0);
    match class {
        // 運算式完整，且每一段都認得 (或另一邊已經夠寬)
        Some(c) if parser.at == parser.tokens.len() && c != Class::Unknown => c,
        _ => words(text),
    }
}

/// 多個授權但沒寫關係：看最嚴的。沒有任何授權是不明
pub fn strictest<S: AsRef<str>>(list: &[S]) -> Class {
    list.iter()
        .map(|l| classify(l.as_ref()))
        .max()
        .unwrap_or(Class::Unknown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expressions_follow_or_and_with() {
        for (text, class) in [
            ("MIT", Class::Ok),
            ("mit", Class::Ok),
            ("MIT/Apache-2.0", Class::Ok),
            ("AGPL-3.0-only", Class::Agpl),
            ("agpl-3.0", Class::Agpl),
            ("GPL-3.0-or-later", Class::Gpl),
            ("GPL-2.0+", Class::Gpl),
            ("LGPL-2.1", Class::Weak),
            ("MPL-2.0", Class::Weak),
            ("SSPL-1.0", Class::Agpl),
            ("MIT OR AGPL-3.0-only", Class::Ok),
            ("MIT AND AGPL-3.0-only", Class::Agpl),
            ("(MIT OR GPL-3.0) AND BSD-3-Clause", Class::Ok),
            ("(MIT AND GPL-3.0) OR AGPL-3.0", Class::Gpl),
            ("MIT AND LicenseRef-Custom", Class::Unknown),
            ("MIT OR LicenseRef-Custom", Class::Ok),
            ("GPL-2.0-only WITH Classpath-exception-2.0", Class::Weak),
            ("GPL-2.0-only WITH Something-else", Class::Gpl),
            ("Apache-2.0 WITH LLVM-exception", Class::Ok),
            ("BUSL-1.1", Class::Unknown),
            ("UNLICENSED", Class::Unknown),
            ("SEE LICENSE IN LICENSE.md", Class::Unknown),
            ("non-standard", Class::Unknown),
            ("", Class::Unknown),
        ] {
            assert_eq!(classify(text), class, "{text}");
        }
    }

    #[test]
    fn free_text_never_hides_a_strict_licence() {
        for (text, class) in [
            (
                "Dual Licensed - GNU AFFERO GPL 3.0 or Artifex Commercial License",
                Class::Agpl,
            ),
            (
                "License :: OSI Approved :: GNU Affero General Public License v3",
                Class::Agpl,
            ),
            (
                "License :: OSI Approved :: GNU Lesser General Public License v3 (LGPLv3)",
                Class::Weak,
            ),
            (
                "License :: OSI Approved :: GNU General Public License v3 (GPLv3)",
                Class::Gpl,
            ),
            ("License :: OSI Approved :: MIT License", Class::Ok),
            // 寫壞的運算式不能因為前半段看起來是 MIT 就通過
            ("MIT AND", Class::Unknown),
            ("MIT) AND AGPL-3.0", Class::Agpl),
            ("MIT, AGPL-3.0", Class::Agpl),
            ("LGPL-2.1, GPL-3.0", Class::Gpl),
            ("GNU Library or Lesser General Public License (LGPL)", Class::Weak),
            ("MIT License with Commons Clause (non-commercial)", Class::Unknown),
        ] {
            assert_eq!(classify(text), class, "{text}");
        }
        // 巢狀過深：不遞迴下去，也不當成通過
        let deep = format!("{}MIT{}", "(".repeat(10_000), ")".repeat(10_000));
        assert_eq!(classify(&deep), Class::Unknown);
    }

    #[test]
    fn a_list_without_a_relation_takes_the_strictest() {
        assert_eq!(strictest(&["MIT", "GPL-3.0-only"]), Class::Gpl);
        assert_eq!(strictest(&["MIT", "ISC"]), Class::Ok);
        assert_eq!(strictest::<&str>(&[]), Class::Unknown);
    }
}

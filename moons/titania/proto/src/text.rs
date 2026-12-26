//! 文字欄位：只能透過驗證產生的型別 (先解析成型別，再使用)。

use crate::artifacts::ARTIFACT_HOST;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use unicode_normalization::{UnicodeNormalization, is_nfc};

/// 驗證失敗：欄位名稱與原因 (不含輸入值，避免把可疑內容送回畫面或 log)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid {
    pub field: &'static str,
    pub reason: &'static str,
}

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.field, self.reason)
    }
}

impl std::error::Error for Invalid {}

/// bidi 控制字元：可讓顯示順序與實際內容不同
pub fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}')
}

/// 零寬字元：看不見卻改變內容
pub fn is_zero_width(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}')
}

/// 其他看不見或空白外觀的字元：soft hyphen、組合字形分隔、韓文填充、行／段分隔、不可見運算子、
/// Unicode tag 字元 (U+E0000–E007F，可夾帶 agent 讀得到、人看不到的文字)
pub fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{180E}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{2061}'..='\u{2064}'
            | '\u{3164}'
            | '\u{FFA0}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

/// 顯示時要換成可見符號的字元 (控制、bidi、零寬與其他看不見的字元)。
pub fn is_hidden(c: char) -> bool {
    c.is_control() || is_bidi_control(c) || is_zero_width(c) || is_invisible(c)
}

/// 全形、上標、連字等相容寫法換成一般的字 (NFKC)
pub fn compat(c: char) -> impl Iterator<Item = char> {
    std::iter::once(c).nfkc()
}

/// 路徑在 macOS (APFS，不分大小寫與 Unicode 正規化) 上的比對鍵：兩個路徑的鍵相同時是同一個檔案。
/// APFS 用 Unicode case folding：`to_lowercase` 不處理的 `ſ`、`ß`、連字等會變成 ASCII 字母 (`hookſ/` 就是 `hooks/`)，
/// 判斷路徑是什麼檔案時也要用這個鍵，不能只轉 ASCII 小寫
pub fn path_key(path: &str) -> String {
    let lower = path.nfd().collect::<String>().to_lowercase();
    let mut out = String::with_capacity(lower.len());
    for c in lower.nfd() {
        match c {
            '\u{17F}' => out.push('s'),
            '\u{DF}' => out.push_str("ss"),
            '\u{FB00}' => out.push_str("ff"),
            '\u{FB01}' => out.push_str("fi"),
            '\u{FB02}' => out.push_str("fl"),
            '\u{FB03}' => out.push_str("ffi"),
            '\u{FB04}' => out.push_str("ffl"),
            '\u{FB05}' | '\u{FB06}' => out.push_str("st"),
            // 字尾的 sigma 與一般的相同
            '\u{3C2}' => out.push('\u{3C3}'),
            c => out.push(c),
        }
    }
    out
}

/// 自由文字的共同規則：NFC、不含控制字元 (允許時只放行 `\n`)、bidi、零寬字元。
pub fn check_text(field: &'static str, s: &str, allow_newline: bool) -> Result<(), Invalid> {
    let bad = |reason| Invalid { field, reason };
    for c in s.chars() {
        if c == '\n' {
            if !allow_newline {
                return Err(bad("line breaks are not allowed"));
            }
        } else if c.is_control() {
            return Err(bad("control characters are not allowed"));
        } else if is_bidi_control(c) {
            return Err(bad("bidirectional control characters are not allowed"));
        } else if is_zero_width(c) {
            return Err(bad("zero-width characters are not allowed"));
        } else if is_invisible(c) {
            return Err(bad("invisible characters are not allowed"));
        }
    }
    if !is_nfc(s) {
        return Err(bad("text must be in Unicode NFC form"));
    }
    Ok(())
}

macro_rules! text_type {
    ($(#[$m:meta])* $name:ident, $check:path) => {
        $(#[$m])*
        #[derive(Clone, PartialEq, Eq, Hash)]
        pub struct $name(String);

        impl $name {
            pub fn parse(s: &str) -> Result<Self, Invalid> {
                $check(s)?;
                Ok(Self(s.to_string()))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = Invalid;
            fn try_from(s: String) -> Result<Self, Invalid> {
                Self::parse(&s)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                Self::parse(&s).map_err(serde::de::Error::custom)
            }
        }
    };
}

fn check_username(s: &str) -> Result<(), Invalid> {
    let ok = (3..=32).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(Invalid {
            field: "user",
            reason: "use 3-32 lowercase letters, digits and '-', starting with a letter",
        })
    }
}

fn check_web_host(s: &str) -> Result<(), Invalid> {
    let bad = |reason| {
        Err(Invalid {
            field: "hostname",
            reason,
        })
    };
    if s.is_empty() || s.len() > 253 || s.ends_with('.') {
        return bad("must be 1-253 characters without a trailing dot");
    }
    let labels: Vec<&str> = s.split('.').collect();
    let label_ok = |l: &&str| {
        (1..=63).contains(&l.len())
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    if !labels.iter().all(label_ok) {
        return bad("use lowercase letters, digits and '-' (IDN as punycode)");
    }
    if labels.len() < 2 && s != "localhost" {
        return bad("use localhost or a name with a dot");
    }
    if !labels[labels.len() - 1].bytes().any(|b| b.is_ascii_lowercase()) {
        return bad("IP addresses are not allowed");
    }
    // Artifact 專用的網域與它的子網域：和 uran 同一個 site 就失去隔離
    if s.ends_with(ARTIFACT_HOST)
        && s[..s.len() - ARTIFACT_HOST.len()]
            .chars()
            .last()
            .is_none_or(|c| c == '.')
    {
        return bad("uran-artifact.localhost is used to isolate artifacts");
    }
    Ok(())
}

fn check_title(s: &str) -> Result<(), Invalid> {
    title(s, 200, "must be 1-200 characters")
}

fn check_gitlab_title(s: &str) -> Result<(), Invalid> {
    title(s, 255, "must be 1-255 characters")
}

fn title(s: &str, max: usize, reason: &'static str) -> Result<(), Invalid> {
    let n = s.chars().count();
    if n == 0 || n > max {
        return Err(Invalid { field: "title", reason });
    }
    if s.trim().is_empty() {
        return Err(Invalid {
            field: "title",
            reason: "must not be blank",
        });
    }
    check_text("title", s, false)
}

fn check_body(s: &str) -> Result<(), Invalid> {
    if s.len() > 65536 {
        return Err(Invalid {
            field: "body",
            reason: "must be at most 65536 bytes",
        });
    }
    check_text("body", s, true)
}

// 檢查放在具名函式 (不寫成 macro 參數中的 closure)：各版本的 rustfmt 格式化結果一致
text_type!(
    /// 帳號：`[a-z][a-z0-9-]{2,31}`
    Username,
    check_username
);
text_type!(
    /// WebUI 的網域 (`web.hostname`)：`localhost` 或小寫的 DNS 名稱，不接受 IP、尾點、萬用字元。
    /// Host 與 Origin 以它位元組完全相等比對。
    WebHost,
    check_web_host
);
impl WebHost {
    /// `localhost` 或 `*.localhost`：瀏覽器解析到 loopback，可由 uran 的本機 CA (名稱限制 `DNS:localhost`) 簽發。
    /// 值已通過 [`check_web_host`]，比對位元組即可 (小寫、無尾點、無空 label)。
    pub fn is_localhost(&self) -> bool {
        self.0 == "localhost" || self.0.ends_with(".localhost")
    }
}

text_type!(
    /// 任務標題：1 到 200 個字元，不含換行
    TaskTitle,
    check_title
);
text_type!(
    /// GitLab 的 MR、Issue 標題：1 到 255 個字元 (GitLab 的上限)，其餘同 [`TaskTitle`]
    GitLabTitle,
    check_gitlab_title
);
text_type!(
    /// 任務內文：0 到 65536 bytes，可換行 (`\n`)
    TaskBody,
    check_body
);

/// 登入密碼：12 到 128 個字元，不含控制字元。Debug 不顯示內容。
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl Password {
    pub fn parse(s: &str) -> Result<Self, Invalid> {
        let n = s.chars().count();
        if !(12..=128).contains(&n) {
            return Err(Invalid {
                field: "password",
                reason: "must be 12-128 characters",
            });
        }
        if s.chars().any(char::is_control) {
            return Err(Invalid {
                field: "password",
                reason: "control characters are not allowed",
            });
        }
        Ok(Self(s.to_string()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(***)")
    }
}

impl<'de> Deserialize<'de> for Password {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).map_err(serde::de::Error::custom)
    }
}

macro_rules! debug_str {
    ($($name:ident),*) => {$(
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Debug::fmt(&self.0, f)
            }
        }
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(&self.0)
            }
        }
    )*};
}
debug_str!(Username, WebHost, TaskTitle, GitLabTitle, TaskBody);

/// 顯示用：把控制、bidi、零寬字元換成可見的 `�` (保留 `\n`)，不刪除，讓使用者知道原本有這些字元。
pub fn visible(s: &str) -> String {
    s.chars()
        .map(|c| if c != '\n' && is_hidden(c) { '\u{FFFD}' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_keys_match_like_apfs() {
        for (a, b) in [
            ("A/b.MD", "a/B.md"),
            ("caf\u{e9}", "CAFE\u{301}"),
            ("\u{212b}", "\u{e5}"),
            ("hook\u{17f}/hooks.j\u{17f}on", "hooks/hooks.json"),
            ("\u{212a}.md", "k.MD"),
            ("\u{1e9e}\u{df}", "ssSS"),
            (
                "\u{fb00}\u{fb01}\u{fb02}\u{fb03}\u{fb04}\u{fb05}\u{fb06}",
                "fffiflffifflstst",
            ),
            ("\u{3a3}\u{3a3}", "\u{3c3}\u{3c2}"),
        ] {
            assert_eq!(path_key(a), path_key(b), "{a} {b}");
        }
        for (a, b) in [("a", "b"), ("cafe", "caf\u{e9}"), ("a/b", "a_b")] {
            assert_ne!(path_key(a), path_key(b), "{a} {b}");
        }
    }

    #[test]
    fn usernames() {
        for ok in ["uran", "puck", "a1-b", &"a".repeat(32)] {
            assert!(Username::parse(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "ab",
            "Uran",
            "1abc",
            "-abc",
            "ab_c",
            "ab c",
            "ａbc",
            &"a".repeat(33),
            "uran\n",
            "ur\u{200B}an",
        ] {
            assert!(Username::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn web_host_is_localhost() {
        for yes in ["localhost", "uran.localhost", "a.b.localhost", "xn--fiq228c.localhost"] {
            assert!(WebHost::parse(yes).unwrap().is_localhost(), "{yes}");
        }
        for no in [
            "localhost.evil.example",
            "xlocalhost.example",
            "uran.localhost.example",
            "localhost-evil.example",
            "evil.example",
            "uran.home.test",
            "uran.local",
        ] {
            assert!(!WebHost::parse(no).unwrap().is_localhost(), "{no}");
        }
        // 變形在 parse 就被拒絕，不會走到判定
        for bad in [
            "xlocalhost",
            "Uran.localhost",
            "uran.localhost.",
            "uran..localhost",
            ".localhost",
            "uran.LOCALHOST",
        ] {
            assert!(WebHost::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn web_hosts() {
        for ok in [
            "localhost",
            "uran.localhost",
            "uran.home.example",
            "a-1.b2.io",
            "xn--fiq228c.tw",
        ] {
            assert!(WebHost::parse(ok).is_ok(), "{ok}");
        }
        for bad in [
            "uran-artifact.localhost",
            "a.uran-artifact.localhost",
            "",
            "uran",
            "Localhost",
            "localhost.",
            "uran.example.",
            ".example.com",
            "*.example.com",
            "127.0.0.1",
            "1.2.3.4",
            "[::1]",
            "::1",
            "a..b",
            "-a.com",
            "a-.com",
            "a.com:443",
            "a.com/x",
            "user@a.com",
            "a com.tw",
            " a.com",
            "a.com\n",
            "ａ.com",
            "a\u{200B}.com",
            "a%2ecom",
        ] {
            assert!(WebHost::parse(bad).is_err(), "{bad:?}");
        }
        assert!(WebHost::parse(&format!("{}.com", "a".repeat(64))).is_err());
        let long = format!("{}.com", vec!["a".repeat(63); 4].join("."));
        assert!(long.len() > 253 && WebHost::parse(&long).is_err());
    }

    #[test]
    fn titles_accept_cjk_and_reject_hidden_characters() {
        assert!(TaskTitle::parse("修正登入流程").is_ok());
        assert!(TaskTitle::parse(&"字".repeat(200)).is_ok());
        let bad = [
            "".to_string(),
            "   ".to_string(),
            "字".repeat(201),
            "a\nb".into(),
            "a\rb".into(),
            "a\u{0}b".into(),
            "a\u{7}b".into(),
            "a\u{85}b".into(),
            "a\u{7F}b".into(),
            "safe\u{202E}txt.exe".into(),
            "a\u{2066}b".into(),
            "a\u{200F}b".into(),
            "a\u{061C}b".into(),
            "a\u{200B}b".into(),
            "a\u{200D}b".into(),
            "a\u{2060}b".into(),
            "\u{FEFF}a".into(),
            // 其他看不見的字元
            "a\u{00AD}b".into(),
            "a\u{2028}b".into(),
            "a\u{2029}b".into(),
            "a\u{2062}b".into(),
            "a\u{3164}b".into(),
            "a\u{115F}b".into(),
            // tag 字元 (ASCII smuggling)：E0001 與 "hi" 的 tag
            "ok\u{E0001}\u{E0068}\u{E0069}".into(),
            "a\u{E007F}".into(),
            // NFD (e + 結合重音)：要求 NFC
            "e\u{301}".into(),
        ];
        for b in bad {
            assert!(TaskTitle::parse(&b).is_err(), "{b:?}");
        }
        assert!(TaskTitle::parse("\u{e9}").is_ok());
    }

    #[test]
    fn bodies_allow_lf_only() {
        assert!(TaskBody::parse("").is_ok());
        assert!(TaskBody::parse("第一行\n第二行").is_ok());
        assert!(TaskBody::parse("a\r\nb").is_err());
        assert!(TaskBody::parse("a\tb").is_err());
        assert!(TaskBody::parse(&"a".repeat(65536)).is_ok());
        assert!(TaskBody::parse(&"a".repeat(65537)).is_err());
    }

    #[test]
    fn passwords() {
        assert!(Password::parse("correct horse battery").is_ok());
        assert!(Password::parse("密碼密碼密碼密碼密碼密碼").is_ok());
        assert!(Password::parse("short").is_err());
        assert!(Password::parse(&"a".repeat(129)).is_err());
        assert!(Password::parse("abcdefghijkl\n").is_err());
        assert_eq!(
            format!("{:?}", Password::parse("abcdefghijklm").unwrap()),
            "Password(***)"
        );
    }

    #[test]
    fn deserialize_rejects_wrong_types_and_bad_text() {
        assert!(serde_json::from_str::<TaskTitle>("\"ok\"").is_ok());
        assert!(serde_json::from_str::<TaskTitle>("1").is_err());
        assert!(serde_json::from_str::<TaskTitle>("null").is_err());
        assert!(serde_json::from_str::<TaskTitle>("\"a\\u202eb\"").is_err());
    }

    #[test]
    fn visible_replaces_hidden_characters() {
        assert_eq!(
            visible("a\u{202E}b\u{200B}c\u{1b}[31m\nd"),
            "a\u{FFFD}b\u{FFFD}c\u{FFFD}[31m\nd"
        );
        assert_eq!(visible("中文"), "中文");
        assert_eq!(visible("a\u{E0068}\u{2028}b"), "a\u{FFFD}\u{FFFD}b");
        // emoji 的 variation selector (U+FE0F) 保留
        assert_eq!(visible("\u{2764}\u{FE0F}"), "\u{2764}\u{FE0F}");
    }
}

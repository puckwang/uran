//! Oberon：uran 的 GitLab connector (唯一持有 bot token 的元件)。
//!
//! - 定期查 bot 的 GitLab To-Do，符合條件的 MR review 與 Issue 回覆交給 core 寫入 Task List
//! - core 要求時，把 MR 或 Issue 的 repo clone 到 agent 的資料夾，並寫入 `CONTEXT.md`
//! - core 清洗過的留言，以 bot 身分發到 GitLab
//!
//! 與 core 之間只有一條控制通道：容器內的 unix socket，core 以 `exec -i uran-oberon /oberon control` 接上。
//! 不開任何 port、不與 agent 或 miranda 相連；對外只經專用的 egress (只放行設定的 GitLab host)。
//! token 只在記憶體中 (由 core 在控制通道的 `init` 交付)，不寫檔、不進環境變數、不寫 log。

pub mod checkout;
pub mod config;
pub mod control;
pub mod dirfd;
pub mod files;
pub mod git;
pub mod github;
pub mod github_app;
pub mod github_ci;
pub mod github_control;
pub mod gitlab;
pub mod host;
pub mod images;
pub mod joblog;
pub mod listing;
pub mod lockfiles;
pub mod markup;
pub mod mirror;
pub mod pipelines;
pub mod poll;
pub mod push;
pub mod redact;
pub mod rest;
pub mod sinks;
pub mod submodule;
pub mod time;
pub mod web;

/// 控制通道一行的上限 (兩個方向)
pub const MAX_LINE: usize = 1024 * 1024;
/// 留言內容的上限：core 清洗前上限 64 KiB，清洗時跳脫 (`<` → `&lt;` 等) 最多變成 4 倍，再加上前綴
pub const MAX_COMMENT: usize = 512 * 1024;

/// 跨程序整合測試的開關環境變數 (只在 `insecure-test-transport` feature 下有作用)
pub const INSECURE_TEST_TRANSPORT_ENV: &str = "OBERON_INSECURE_TEST_TRANSPORT";

/// 以 http 連假的 GitLab：必須同時以 `--features insecure-test-transport` 編譯，且環境變數為 `1`。
/// 正式 image 不啟用這個 feature：環境變數再怎麼設都沒有作用 (fail closed)。
pub fn insecure_test_transport(value: Option<&str>) -> bool {
    cfg!(feature = "insecure-test-transport") && value == Some("1")
}

/// agent 名稱：小寫英數與 `-`，英文字母開頭，最長 32 字元 (與 core 相同)。
pub fn valid_agent(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// 終端機與 Markdown 中不安全的字元：控制字元、bidi、零寬。
pub fn is_unsafe(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// 移除不安全字元並截斷到 `max` 個字元 (單行時換行改為空白)。
pub fn clean(s: &str, max: usize, single_line: bool) -> String {
    clean_clipped(s, max, single_line).0
}

/// 同 [`clean`]，另回傳是否因 `max` 截斷 (移除的不安全字元不算)。
pub fn clean_clipped(s: &str, max: usize, single_line: bool) -> (String, bool) {
    let mut chars = s.chars().filter(|c| !is_unsafe(*c)).map(|c| {
        if single_line && (c == '\n' || c == '\t') {
            ' '
        } else {
            c
        }
    });
    let out = chars.by_ref().take(max).collect();
    (out, chars.next().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_names() {
        for ok in ["main", "a", "reviewer-2"] {
            assert!(valid_agent(ok), "{ok}");
        }
        for bad in [
            "",
            "Main",
            "1a",
            "-a",
            "a_b",
            "a/b",
            "../x",
            ".",
            "a\n",
            &"a".repeat(33),
        ] {
            assert!(!valid_agent(bad), "{bad:?}");
        }
    }

    #[test]
    fn insecure_transport_needs_the_feature_and_the_variable() {
        // 正式編譯 (沒有 feature) 時，環境變數不能讓 oberon 改用 http
        assert_eq!(
            insecure_test_transport(Some("1")),
            cfg!(feature = "insecure-test-transport")
        );
        for v in [
            None,
            Some(""),
            Some("0"),
            Some("true"),
            Some("yes"),
            Some(" 1"),
            Some("1\n"),
        ] {
            assert!(!insecure_test_transport(v), "{v:?}");
        }
    }

    #[test]
    fn production_image_does_not_enable_test_features() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let containerfile = std::fs::read_to_string(root.join("Containerfile")).unwrap();
        let builds: Vec<&str> = containerfile.lines().filter(|l| l.contains("cargo build")).collect();
        assert_eq!(builds.len(), 1, "{builds:?}");
        assert!(
            !builds[0].contains("--features") && !builds[0].contains("--all-features"),
            "{}",
            builds[0]
        );
        let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        let features: toml_lite::Section = toml_lite::section(&manifest, "features");
        assert!(
            features.get("default").is_none_or(|v| !v.contains("insecure")),
            "default features must not include the insecure test transport"
        );
    }

    /// 只讀 `[features]` 的簡易解析 (oberon 不依賴 toml crate)
    mod toml_lite {
        pub type Section = std::collections::HashMap<String, String>;
        pub fn section(text: &str, name: &str) -> Section {
            let mut out = Section::new();
            let mut inside = false;
            for line in text.lines().map(str::trim) {
                if line.starts_with('[') {
                    inside = line == format!("[{name}]");
                } else if inside && let Some((k, v)) = line.split_once('=') {
                    out.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
            out
        }
    }

    #[test]
    fn clean_strips_controls_and_bidi() {
        assert_eq!(clean("a\u{1b}[2Jb\u{202E}c\u{200B}d", 100, true), "a[2Jbcd");
        assert_eq!(clean("x\ny\tz", 100, true), "x y z");
        assert_eq!(clean("x\ny", 100, false), "x\ny");
        assert_eq!(clean("中文字串", 2, true), "中文");
    }

    /// 截斷以清除後的字元數判斷：剛好 `max` 不算截斷，移除的不安全字元不算
    #[test]
    fn clean_clipped_reports_only_real_cuts() {
        assert_eq!(clean_clipped("中文字串", 4, true), ("中文字串".into(), false));
        assert_eq!(clean_clipped("中文字串", 3, true), ("中文字".into(), true));
        assert_eq!(
            clean_clipped("ab\u{1b}\u{202E}\u{200B}", 2, false),
            ("ab".into(), false)
        );
        assert_eq!(clean_clipped("ab\u{1b}c", 2, false), ("ab".into(), true));
        assert_eq!(clean_clipped("", 0, false), (String::new(), false));
        assert_eq!(clean_clipped("a", 0, false), (String::new(), true));
    }
}

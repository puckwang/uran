//! `uran claude add` 與 WebUI 的來源：GitHub、GitLab 的網址轉成內部的來源格式。
//!
//! | 輸入 | 結果 |
//! |---|---|
//! | `https://github.com/<o>/<r>[.git]` | `github:<o>/<r>:` (預設分支) |
//! | `https://github.com/<o>/<r>/tree/<ref>/<path>` (或 `blob`) | `github:<o>/<r>@<SHA>/<path>` (ref 是完整 SHA) 或 `github:<o>/<r>:<ref>/<path>` |
//! | `https://<gitlab.url 的 host>/<專案>[/-/tree/<ref>/<path>]` | `gitlab:<專案>@<SHA>/<path>` 或 `gitlab:<專案>:<ref>/<path>` |
//! | `github:`、`gitlab:`、`<plugin>@<marketplace>`、本機路徑 | 原樣 |
//!
//! `:<ref>` 的形式在取得時由 oberon-github (`git ls-remote`) 或 oberon (GitLab API) 解析成當下的 commit，
//! 預覽顯示固定後的來源 (`@<SHA>`)，記錄的也是它。
//!
//! 只接受 https、沒有帳號密碼、host 完全相同 (GitHub 只有 `github.com`；GitLab 只有設定的 `gitlab.url`)，
//! 路徑只含英數與 `._-/` (不解 percent-encoding：`%` 一律拒絕)，不可有 `.`、`..` 或空的段落。

use crate::error::{Error, Result};

const MAX_URL: usize = 2048;

fn bad(input: &str, why: &str) -> Error {
    Error::new(format!(
        "unsupported source {:?}: {why}; use a GitHub or GitLab URL (https://github.com/<owner>/<repo>/tree/<branch, tag or commit>/<path>), github:, gitlab:, <plugin>@<marketplace> or a local path",
        crate::sanitize::terminal_safe(input)
    ))
}

/// 路徑的一段：英數與 `._-`，不是 `.`、`..`，不以 `-` 開頭
fn seg_ok(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn is_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `<ref>/<path>` 的段落 → 內部格式的後半 (`@<SHA>/<path>` 或 `:<ref>/<path>`)
fn ref_part(segs: &[&str]) -> String {
    match segs.split_first() {
        None => ":".into(),
        Some((first, rest)) if is_sha(first) => {
            if rest.is_empty() {
                format!("@{first}")
            } else {
                format!("@{first}/{}", rest.join("/"))
            }
        }
        Some(_) => format!(":{}", segs.join("/")),
    }
}

/// `https://<authority>/<path>` → (authority, 路徑的段落)；query 與 fragment 去掉
fn split_url(input: &str) -> Result<(&str, Vec<&str>)> {
    let rest = input
        .strip_prefix("https://")
        .ok_or_else(|| bad(input, "only https URLs"))?;
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if authority.is_empty() || authority.contains('@') {
        return Err(bad(input, "no user name or password in the URL"));
    }
    let segs: Vec<&str> = path
        .trim_end_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    if path.contains("//") || !segs.iter().all(|s| *s == "-" || seg_ok(s)) {
        return Err(bad(input, "the path may only contain letters, digits, . _ - and /"));
    }
    Ok((authority, segs))
}

/// `tree`、`blob` 之後的部分；沒有時為預設分支
fn after_tree<'a>(input: &str, segs: &'a [&'a str]) -> Result<&'a [&'a str]> {
    match segs.split_first() {
        None => Ok(&[]),
        Some((&("tree" | "blob"), rest)) if !rest.is_empty() => Ok(rest),
        _ => Err(bad(
            input,
            "the URL must point to a repository, or a folder or file in it (…/tree/… or …/blob/…)",
        )),
    }
}

/// `gitlab.url` 的 authority 與路徑前綴 (例 `https://example.com/gitlab` → (`example.com`, [`gitlab`]))
fn gitlab_base(url: &str) -> Option<(String, Vec<String>)> {
    let rest = url.strip_prefix("https://")?;
    let (auth, path) = rest.split_once('/').unwrap_or((rest, ""));
    let prefix = path.split('/').filter(|s| !s.is_empty()).map(str::to_string).collect();
    Some((auth.to_ascii_lowercase(), prefix))
}

/// 來源 → 內部格式 (見模組說明)。`gitlab_url` 為設定的 `gitlab.url` (沒有設定時為空字串)
pub fn normalize(input: &str, gitlab_url: &str) -> Result<String> {
    if !input.starts_with("https://") && !input.starts_with("http://") {
        return Ok(input.to_string());
    }
    if input.len() > MAX_URL || input.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(bad(input, "too long or contains spaces"));
    }
    let (authority, segs) = split_url(input)?;
    let host = authority.to_ascii_lowercase();
    if host == "github.com" || host == "www.github.com" {
        let [owner, repo, rest @ ..] = segs.as_slice() else {
            return Err(bad(input, "missing <owner>/<repo>"));
        };
        let repo = repo.strip_suffix(".git").unwrap_or(repo);
        if repo.is_empty() || repo.starts_with('.') {
            return Err(bad(input, "invalid repository name"));
        }
        let r = after_tree(input, rest)?;
        return Ok(format!("github:{owner}/{repo}{}", ref_part(r)));
    }
    let Some((gl_host, prefix)) = gitlab_base(gitlab_url).filter(|(h, _)| !h.is_empty() && *h == host) else {
        return Err(bad(
            input,
            "only github.com and the configured gitlab.url are supported",
        ));
    };
    let segs = segs
        .strip_prefix(prefix.iter().map(String::as_str).collect::<Vec<_>>().as_slice())
        .ok_or_else(|| {
            bad(
                input,
                &format!("the URL is not under the configured GitLab ({gl_host})"),
            )
        })?;
    let (project, rest): (Vec<&str>, &[&str]) = match segs.iter().position(|s| *s == "-") {
        Some(i) => (segs[..i].to_vec(), after_tree(input, &segs[i + 1..])?),
        None => (segs.to_vec(), &[]),
    };
    let mut project = project.join("/");
    if let Some(p) = project.strip_suffix(".git") {
        project = p.to_string();
    }
    if !crate::config::valid_gitlab_path(&project, 2) {
        return Err(bad(input, "missing <group>/<project>"));
    }
    if segs.iter().position(|s| *s == "-").is_none() && project.split('/').any(|s| s == "tree" || s == "blob") {
        return Err(bad(
            input,
            "GitLab folder URLs look like <project>/-/tree/<branch>/<path>",
        ));
    }
    Ok(format!("gitlab:{project}{}", ref_part(rest)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
    const GL: &str = "https://git.example.com";

    #[test]
    fn urls_become_sources() {
        for (url, want) in [
            ("https://github.com/o/r", "github:o/r:".to_string()),
            ("https://github.com/o/r.git", "github:o/r:".into()),
            ("https://www.github.com/o/r/", "github:o/r:".into()),
            ("https://GitHub.com/o/r", "github:o/r:".into()),
            (
                "https://github.com/o/r/tree/main/skills/pdf",
                "github:o/r:main/skills/pdf".into(),
            ),
            (
                "https://github.com/o/r/tree/feature/x/skills/a?tab=readme#top",
                "github:o/r:feature/x/skills/a".into(),
            ),
            (
                "https://github.com/o/r/blob/v1.0/rules/style.md",
                "github:o/r:v1.0/rules/style.md".into(),
            ),
            (
                &format!("https://github.com/o/r/tree/{SHA}/a"),
                format!("github:o/r@{SHA}/a"),
            ),
            (
                &format!("https://github.com/o/r/tree/{SHA}"),
                format!("github:o/r@{SHA}"),
            ),
            ("https://git.example.com/g/p", "gitlab:g/p:".into()),
            ("https://git.example.com/g/sub/p.git", "gitlab:g/sub/p:".into()),
            (
                "https://git.example.com/g/p/-/tree/main/skills/a",
                "gitlab:g/p:main/skills/a".into(),
            ),
            (
                "https://git.example.com/g/p/-/blob/feature/x/rules/s.md",
                "gitlab:g/p:feature/x/rules/s.md".into(),
            ),
            (
                &format!("https://git.example.com/g/p/-/tree/{SHA}/a"),
                format!("gitlab:g/p@{SHA}/a"),
            ),
            // 不是網址：原樣
            ("github:o/r@x", "github:o/r@x".into()),
            ("review@puck-orbit", "review@puck-orbit".into()),
            ("./local/skill", "./local/skill".into()),
        ] {
            assert_eq!(normalize(url, GL).unwrap(), want, "{url}");
        }
        // gitlab.url 有路徑前綴
        assert_eq!(
            normalize(
                "https://example.com/gitlab/g/p/-/tree/main/a",
                "https://example.com/gitlab"
            )
            .unwrap(),
            "gitlab:g/p:main/a"
        );
    }

    #[test]
    fn unsafe_urls_are_refused() {
        for url in [
            "http://github.com/o/r",
            "https://user:pw@github.com/o/r",
            "https://github.com@evil.com/o/r",
            "https://evil.com/o/r",
            "https://github.com.evil.com/o/r",
            "https://raw.githubusercontent.com/o/r/main/a",
            "https://git.example.com:8443/g/p",
            "https://github.com/o",
            "https://github.com/o/r/issues/1",
            "https://github.com/o/r/tree",
            "https://github.com/o/r/tree/main/../../etc",
            "https://github.com/o/r/tree/main/%2e%2e/x",
            "https://github.com/o/r/tree/main//x",
            "https://github.com/o/r/tree/main/a b",
            "https://github.com/o/r/tree/-main",
            "https://github.com/o/.git",
            "https://github.com/o/r/tree/main/a\\b",
            "https://github.com/o/r/tree/main/a\nb",
            "https://git.example.com/g",
            "https://git.example.com/g/p/-/issues/1",
            "https://git.example.com/g/p/tree/main/a",
            "https://git.example.com/g/p/-/tree",
            "https://git.example.com/other/../g/p",
        ] {
            assert!(normalize(url, GL).is_err(), "{url:?}");
        }
        // GitLab 沒有設定：GitLab 網址拒絕
        assert!(normalize("https://git.example.com/g/p", "").is_err());
        // gitlab.url 有前綴：前綴以外的路徑拒絕
        assert!(normalize("https://example.com/g/p", "https://example.com/gitlab").is_err());
        assert!(normalize(&format!("https://github.com/o/r/tree/main/{}", "a".repeat(MAX_URL)), GL).is_err());
    }
}

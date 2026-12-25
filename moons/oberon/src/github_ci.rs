//! GitHub Actions 的設定檔：改到這些檔案的 push 要使用者核准。
//!
//! - `.github/workflows/`、`.github/actions/` 底下的所有檔案
//! - workflow 與本機 action 以 `uses: ./<路徑>` 引用的本機 action：整個目錄
//!
//! workflow 執行的一般腳本不算 (與 GitLab 相同)。

use std::collections::BTreeSet;
use std::path::Path;

use crate::git::Git;

const WORKFLOWS: &str = ".github/workflows/";
const ACTIONS: &str = ".github/actions/";
/// 最多讀幾個設定檔 (超過時視為不完整：任何 action 的檔案都算)
const MAX_FILES: usize = 200;
/// 最多列出 repo 的幾個檔案
const MAX_PATHS: usize = 500_000;

/// 一個版本引用的本機 action
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Refs {
    /// 目錄 (不含結尾的 `/`；repo 根目錄為空字串)
    dirs: BTreeSet<String>,
    /// 沒有看完所有設定檔
    incomplete: bool,
}

impl Refs {
    pub fn merge(&mut self, other: Refs) {
        self.dirs.extend(other.dirs);
        self.incomplete |= other.incomplete;
    }
}

/// workflow 檔 (GitHub 要求 token 有 `workflows` 權限)
pub fn is_workflow(path: &str) -> bool {
    lower_starts(path, WORKFLOWS)
}

fn lower_starts(path: &str, prefix: &str) -> bool {
    path.get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(prefix))
}

fn action_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    ["action.yml", "action.yaml"]
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n))
}

/// `uses: ./<路徑>` 的目錄：YAML 的各種寫法都收 (引號、`- uses:`、flow mapping、`"uses" :`、下一行的值)。
/// 只看文字：多收只是多問一次。`..` 或含跳脫的寫法無法判斷，回傳 `incomplete`
pub fn local_uses(yaml: &str) -> Refs {
    let mut out = Refs::default();
    // 以 `./` 開頭的純量：前一個字元是空白、引號、`:`、`[`、`{`、`,` 或開頭
    for (i, _) in yaml.match_indices("./") {
        let before = yaml[..i].chars().next_back();
        if !before.is_none_or(|c| c.is_whitespace() || matches!(c, '"' | '\'' | ':' | '[' | '{' | ',')) {
            continue;
        }
        let raw: String = yaml[i + 2..]
            .chars()
            .take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '}' | ']' | ','))
            .collect();
        if raw.contains('\\') || raw.split('/').any(|s| s == "..") {
            out.incomplete = true;
            continue;
        }
        let dir: Vec<&str> = raw.split('/').filter(|s| !s.is_empty() && *s != ".").collect();
        out.dirs.insert(dir.join("/"));
    }
    // 引號內的跳脫 (`"\x2e/…"`)、anchor 之類的寫法看不出引用了什麼
    let odd = |l: &str| l.contains("uses") && (l.contains('\\') || l.contains('*') || l.contains('&'));
    out.incomplete |= yaml.lines().any(odd);
    out
}

/// `uses: ./<used>` 是否指到 repo 的目錄 `dir`。不分大小寫 (Windows、macOS 的 runner)；`used` 可以多一段前綴
/// (`actions/checkout` 以 `path` 放在子目錄)
fn points_to(used: &str, dir: &str) -> bool {
    let (used, dir) = (used.to_ascii_lowercase(), dir.to_ascii_lowercase());
    used == dir || !dir.is_empty() && used.strip_suffix(&dir).is_some_and(|r| r.ends_with('/'))
}

/// `rev` 的 workflow 與它們引用的本機 action (含 action 再引用的)
pub async fn refs(git: &Git, dir: &Path, rev: &str) -> Result<Refs, String> {
    let paths = git.paths(dir, rev, MAX_PATHS).await?;
    let mut out = Refs::default();
    let mut queue: Vec<&String> = paths
        .iter()
        .filter(|p| lower_starts(p, WORKFLOWS) || lower_starts(p, ACTIONS) && action_file(p))
        .collect();
    let mut seen: BTreeSet<&String> = queue.iter().copied().collect();
    while let Some(path) = queue.pop() {
        if seen.len() > MAX_FILES {
            out.incomplete = true;
            break;
        }
        // 不是文字或太大的檔案：看不出引用了什麼
        let Ok(text) = git.show(dir, &format!("{rev}:{path}")).await else {
            out.incomplete = true;
            continue;
        };
        let found = local_uses(&text);
        let new: Vec<&String> = found.dirs.difference(&out.dirs).collect();
        let mut dirs = BTreeSet::new();
        for p in paths.iter().filter(|p| action_file(p)) {
            let dir = p.rsplit_once('/').map_or("", |(d, _)| d);
            if new.iter().any(|d| points_to(d, dir)) {
                dirs.insert(dir.to_string());
                if seen.insert(p) {
                    queue.push(p);
                }
            }
        }
        out.dirs.extend(dirs);
        out.merge(found);
    }
    // 看不出引用了哪些：repo 裡的 action 都當作有引用
    if out.incomplete {
        let actions = paths.iter().filter(|p| action_file(p));
        out.dirs
            .extend(actions.map(|p| p.rsplit_once('/').map_or("", |(d, _)| d).to_string()));
    }
    Ok(out)
}

/// `files` 中屬於 CI 設定的 (保留原本的順序)
pub fn touches(files: &[String], refs: &Refs) -> Vec<String> {
    files
        .iter()
        .filter(|f| {
            lower_starts(f, WORKFLOWS)
                || lower_starts(f, ACTIONS)
                || action_file(f) && (refs.incomplete || refs.dirs.contains(""))
                || refs.dirs.iter().any(|d| {
                    !d.is_empty() && lower_starts(f, d) && matches!(f.as_bytes().get(d.len()), None | Some(b'/'))
                })
        })
        .cloned()
        .collect()
}

/// 核准摘要最先列出的：workflow 檔
pub fn primary(ci_files: &[String]) -> Vec<String> {
    ci_files.iter().filter(|f| is_workflow(f)).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }

    fn dirs(l: &[&str]) -> BTreeSet<String> {
        v(l).into_iter().collect()
    }

    #[test]
    fn local_actions_are_found_in_every_yaml_form() {
        let yaml = "jobs:\n  a:\n    steps:\n      - uses: ./build/action\n      - uses: \"./quoted\"\n      - { uses: './flow', with: {} }\n      - \"uses\" : ./spaced/\n      - uses:\n          ./next-line\n      - uses: actions/checkout@v4\n      - uses: ./a/./b//c\n  b:\n    uses: ./.github/workflows/reuse.yml\n";
        let r = local_uses(yaml);
        assert_eq!(
            r.dirs,
            dirs(&[
                "build/action",
                "quoted",
                "flow",
                "spaced",
                "next-line",
                "a/b/c",
                ".github/workflows/reuse.yml"
            ])
        );
        assert!(!r.incomplete);
        assert_eq!(local_uses("- uses: ./\n").dirs, dirs(&[""]));
        // 看不出引用了什麼：視為不完整
        for odd in [
            "- uses: ./x/../../y",
            "- uses: \"\\x2e/hidden\"",
            "- uses: *anchor",
            "- uses: &a ./x",
        ] {
            assert!(local_uses(odd).incomplete, "{odd}");
        }
        assert_eq!(local_uses("run: ../x/./y a./b"), Refs::default());
    }

    #[test]
    fn actions_are_found_through_a_checkout_folder() {
        for (used, dir, yes) in [
            ("tools/act", "tools/act", true),
            ("Tools/ACT", "tools/act", true),
            ("src/tools/act", "tools/act", true),
            ("xtools/act", "tools/act", false),
            ("tools", "tools/act", false),
            ("src", "", false),
            ("", "", true),
        ] {
            assert_eq!(points_to(used, dir), yes, "{used} {dir}");
        }
    }

    #[test]
    fn ci_files_include_workflows_and_referenced_actions() {
        let mut r = local_uses("uses: ./tools/act\n");
        let files = v(&[
            ".github/workflows/ci.yml",
            ".GitHub/Workflows/x.yml",
            ".github/actions/setup/run.sh",
            "tools/act/index.js",
            "tools/act",
            "tools/action.txt",
            "src/main.rs",
            "other/action.yml",
            ".github/CODEOWNERS",
        ]);
        assert_eq!(
            touches(&files, &r),
            v(&[
                ".github/workflows/ci.yml",
                ".GitHub/Workflows/x.yml",
                ".github/actions/setup/run.sh",
                "tools/act/index.js",
                "tools/act"
            ])
        );
        // 大小寫不同的同一個目錄 (Windows、macOS 的 runner)
        assert_eq!(touches(&v(&["Tools/Act/x", "tools/actx/y"]), &r), v(&["Tools/Act/x"]));
        r.incomplete = true;
        assert!(touches(&files, &r).contains(&"other/action.yml".to_string()));
        assert_eq!(
            primary(&touches(&files, &r)),
            v(&[".github/workflows/ci.yml", ".GitHub/Workflows/x.yml"])
        );
    }
}

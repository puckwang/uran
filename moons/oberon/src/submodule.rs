//! submodule：clone、checkout 新建的 repo 時一併交付 submodule。只交付同一個 GitLab、在範圍內的專案
//! (同樣經 mirror、sparse 排除 Claude 設定)；其他 (別的主機、範圍外、`file:`、`ext::`、`-` 開頭、不合法的路徑、
//! commit 不在任何分支上) 略過並列出原因。`.gitmodules` 以 `git config --blob` 解析，`update = !cmd` 之類的設定
//! 一律不讀、不執行；巢狀最多 [`MAX_DEPTH`] 層、總數最多 [`MAX_TOTAL`] 個。

use serde::Serialize;

use crate::checkout::{Env, HEADS, Target, deliver, repo_target, resolve_project};
use crate::config::Init;
use crate::gitlab::{GitLab, Project};

/// 巢狀的層數上限 (1：只有第一層)
pub const MAX_DEPTH: usize = 2;
/// 一次交付的 submodule 總數上限 (含略過的)
pub const MAX_TOTAL: usize = 20;

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Sub {
    /// agent 資料夾內的相對路徑 (core 登記 repo 用)
    pub rel: String,
    /// agent 容器內的路徑
    pub repo: String,
    pub project_id: u64,
    pub project: String,
    pub head: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Skipped {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Default, Serialize, PartialEq, Eq)]
pub struct Subs {
    pub submodules: Vec<Sub>,
    pub skipped: Vec<Skipped>,
}

impl Subs {
    pub fn is_empty(&self) -> bool {
        self.submodules.is_empty() && self.skipped.is_empty()
    }
}

/// `.gitmodules` 的 url 對到這個 GitLab 的專案路徑 (`group/project`)。`base` 是 `gitlab.url`，`parent` 是上層專案的路徑
/// (相對 url `../x` 以它為基準)。只接受：相對路徑、與 `base` 相同 scheme 與主機 (含 port、路徑前綴) 的 https/http URL、
/// 同一主機的 `git@host:path` 與 `ssh://git@host/path`。其他一律拒絕 (fail closed)
pub fn project_path(url: &str, base: &str, parent: &str) -> Result<String, &'static str> {
    if url.is_empty()
        || url.len() > 1024
        || url.starts_with('-')
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
        || url.contains(['%', '?', '#', '\\'])
    {
        return Err("invalid url");
    }
    let path = if url.starts_with("./") || url.starts_with("../") {
        // 相對於上層專案的 remote：上層的路徑再套用 `..` 與 `.`
        let mut segs: Vec<&str> = parent.split('/').collect();
        for part in url.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    segs.pop().ok_or("relative url leaves the GitLab")?;
                }
                p => segs.push(p),
            }
        }
        if segs.is_empty() {
            return Err("relative url leaves the GitLab");
        }
        segs.join("/")
    } else {
        let (scheme, rest) = base.split_once("://").ok_or("invalid gitlab.url")?;
        let (host, prefix) = match rest.split_once('/') {
            Some((h, p)) => (h, p.trim_end_matches('/')),
            None => (rest, ""),
        };
        let host_only = host.rsplit_once(':').map_or(host, |(h, _)| h);
        let strip_prefix = |p: &str| -> Result<String, &'static str> {
            let p = p.trim_start_matches('/');
            if prefix.is_empty() {
                return Ok(p.to_string());
            }
            p.strip_prefix(prefix)
                .and_then(|r| r.strip_prefix('/'))
                .map(str::to_string)
                .ok_or("not on the configured GitLab")
        };
        if let Some(r) = url.strip_prefix(&format!("{scheme}://")) {
            let (h, p) = r.split_once('/').ok_or("not on the configured GitLab")?;
            if h.contains('@') || !h.eq_ignore_ascii_case(host) {
                return Err("not on the configured GitLab");
            }
            strip_prefix(p)?
        } else if let Some(r) = url.strip_prefix("ssh://git@") {
            let (h, p) = r.split_once('/').ok_or("not on the configured GitLab")?;
            let h = h.rsplit_once(':').map_or(h, |(h, _)| h);
            if !h.eq_ignore_ascii_case(host_only) {
                return Err("not on the configured GitLab");
            }
            p.to_string()
        } else if let Some(r) = url.strip_prefix("git@") {
            let (h, p) = r.split_once(':').ok_or("not on the configured GitLab")?;
            if !h.eq_ignore_ascii_case(host_only) || p.starts_with('/') {
                return Err("not on the configured GitLab");
            }
            p.to_string()
        } else {
            return Err("not on the configured GitLab");
        }
    };
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    if !crate::config::valid_path(path, 2) {
        return Err("not a GitLab project path");
    }
    Ok(path.to_string())
}

/// [`deliver_all`] 的錯誤 (讀不到上層 repo 的 gitlink 等) 不讓上層的交付失敗：記成略過
#[allow(clippy::too_many_arguments)]
pub async fn deliver_or_skip(
    gl: &GitLab,
    cfg: &Init,
    env: &Env<'_>,
    project: &Project,
    agent: &str,
    rel: &str,
    head: &str,
    out: &mut Subs,
) {
    if let Err(e) = deliver_all(gl, cfg, env, project, agent, rel, head, 1, out).await {
        out.skipped.push(Skipped {
            path: crate::clean(rel, 512, true),
            reason: crate::clean(&format!("submodules: {e}"), 200, true),
        });
    }
}

/// `rel` (剛交付的 `project` repo，`head` 為交付的 commit) 底下的 submodule 逐一交付 (同一個 GitLab、範圍內)。
/// 遞迴到 [`MAX_DEPTH`] 層；略過的寫進 `out.skipped`。只有讀不到上層 repo 時錯誤
#[allow(clippy::too_many_arguments)]
pub fn deliver_all<'a>(
    gl: &'a GitLab,
    cfg: &'a Init,
    env: &'a Env<'a>,
    project: &'a Project,
    agent: &'a str,
    rel: &'a str,
    head: &'a str,
    depth: usize,
    out: &'a mut Subs,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
    Box::pin(async move {
        let mirror = env.mirrors.path(project.id);
        let (links, more) = env.git.gitlinks(&mirror, head, MAX_TOTAL).await?;
        if more {
            out.skipped.push(Skipped {
                path: crate::clean(rel, 512, true),
                reason: format!("more than {MAX_TOTAL} submodules: only the first {MAX_TOTAL} are considered"),
            });
        }
        if links.is_empty() {
            return Ok(());
        }
        let modules = env.git.gitmodules(&mirror, head).await?;
        for (sha, path) in links {
            let shown = format!("{rel}/{path}");
            macro_rules! skip {
                ($reason:expr) => {
                    out.skipped.push(Skipped {
                        path: crate::clean(&shown, 512, true),
                        reason: $reason,
                    })
                };
            }
            if out.submodules.len() + out.skipped.len() >= MAX_TOTAL {
                skip!(format!("more than {MAX_TOTAL} submodules"));
                continue;
            }
            if depth > MAX_DEPTH {
                skip!(format!("nested deeper than {MAX_DEPTH} levels"));
                continue;
            }
            let sub_rel = format!("{rel}/{path}");
            if !crate::push::valid_rel(&sub_rel) {
                skip!("unsupported path".into());
                continue;
            }
            let Some((_, url)) = modules.iter().find(|(p, _)| *p == path) else {
                skip!("not listed in .gitmodules".into());
                continue;
            };
            let target = match project_path(url, &cfg.url, &project.path_with_namespace) {
                Ok(p) => p,
                Err(e) => {
                    skip!(e.into());
                    continue;
                }
            };
            let sub = match resolve_project(gl, cfg, &target).await {
                Ok(p) => p,
                Err(e) => {
                    skip!(format!(
                        "{target} is outside the GitLab scope or not found ({})",
                        crate::clean(&e, 120, true)
                    ));
                    continue;
                }
            };
            let branch = match crate::git::default_branch(sub.default_branch.as_deref()) {
                Ok(b) => b.to_string(),
                Err(e) => {
                    skip!(e);
                    continue;
                }
            };
            // checkout 留下的空目錄 (gitlink) 換成 submodule 的 repo；有內容時不動。空目錄在交付完成時才取代：
            // 失敗時留著，否則 git 視為刪除了 submodule
            let placeholder = match empty_placeholder(env, agent, &sub_rel) {
                Ok(p) => p,
                Err(e) => {
                    skip!(e);
                    continue;
                }
            };
            let t = Target {
                refspecs: vec![HEADS.to_string()],
                tip: sha.clone(),
                expected: sha.clone(),
                branch,
                diff_stat: false,
                placeholder,
                open_mrs: None,
            };
            match deliver(cfg, env, &sub, agent, &sub_rel, &t).await {
                Ok(d) => {
                    out.submodules.push(Sub {
                        rel: sub_rel.clone(),
                        repo: d.repo,
                        project_id: sub.id,
                        project: crate::clean(&sub.path_with_namespace, 255, true),
                        head: d.head.clone(),
                    });
                    if d.created
                        && let Err(e) = deliver_all(gl, cfg, env, &sub, agent, &sub_rel, &d.head, depth + 1, out).await
                    {
                        out.skipped.push(Skipped {
                            path: crate::clean(&shown, 512, true),
                            reason: crate::clean(&format!("its submodules: {e}"), 200, true),
                        });
                    }
                }
                Err(e) => out.skipped.push(Skipped {
                    path: crate::clean(&shown, 512, true),
                    reason: crate::clean(&e, 200, true),
                }),
            }
        }
        Ok(())
    })
}

/// submodule 的路徑：不存在 (`false`)，或是 checkout 留下的空目錄 (`true`)。其他 (有內容、symlink、檔案) 錯誤
fn empty_placeholder(env: &Env<'_>, agent: &str, rel: &str) -> Result<bool, String> {
    let t = repo_target(env.root, agent, rel)?;
    if !t.exists {
        return Ok(false);
    }
    let dir = t.parent.sub(&t.name)?.ok_or("path changed meanwhile")?;
    let empty = std::fs::read_dir(dir.path())
        .map_err(|e| e.to_string())?
        .next()
        .is_none();
    if !empty {
        return Err("path already has files".into());
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://gitlab.example.com";

    #[test]
    fn urls_map_to_projects_on_this_gitlab_only() {
        let p = |u: &str| project_path(u, BASE, "g/sub/app");
        for (url, want) in [
            ("../lib.git", "g/sub/lib"),
            ("../lib", "g/sub/lib"),
            ("../../other/lib.git", "g/other/lib"),
            ("./child", "g/sub/app/child"),
            ("https://gitlab.example.com/g/lib.git", "g/lib"),
            ("https://GITLAB.example.com/g/lib", "g/lib"),
            ("https://gitlab.example.com/g/lib/", "g/lib"),
            ("git@gitlab.example.com:g/lib.git", "g/lib"),
            ("ssh://git@gitlab.example.com/g/lib.git", "g/lib"),
            ("ssh://git@gitlab.example.com:2222/g/lib.git", "g/lib"),
        ] {
            assert_eq!(p(url).as_deref(), Ok(want), "{url}");
        }
        for url in [
            "",
            "-u",
            "--upload-pack=touch /tmp/x",
            "../../../../x",
            "../../../x",
            "..",
            "https://evil.example.com/g/lib.git",
            "https://gitlab.example.com.evil.com/g/lib.git",
            "https://user@gitlab.example.com/g/lib.git",
            "https://gitlab.example.com@evil.com/g/lib.git",
            "http://gitlab.example.com/g/lib.git",
            "https://gitlab.example.com:8443/g/lib.git",
            "https://gitlab.example.com/g/../../etc",
            "https://gitlab.example.com/g/%2e%2e/lib",
            "https://gitlab.example.com/g/lib?x=1",
            "https://gitlab.example.com/lib",
            "git@evil.example.com:g/lib.git",
            "git@gitlab.example.com:/g/lib.git",
            "ssh://git@evil.example.com/g/lib.git",
            "ssh://root@gitlab.example.com/g/lib.git",
            "file:///etc/passwd",
            "/srv/git/lib.git",
            "ext::sh -c touch% /tmp/x",
            "git://gitlab.example.com/g/lib.git",
            "../lib name",
            "../lib\n",
            "..\\lib",
            "../.hidden/lib",
            "../-lib",
        ] {
            assert!(p(url).is_err(), "{url}: {:?}", p(url));
        }
        // gitlab.url 有路徑前綴：同一個前綴才算
        let pre = |u: &str| project_path(u, "https://h.example.com/gitlab", "g/app");
        assert_eq!(pre("https://h.example.com/gitlab/g/lib.git").as_deref(), Ok("g/lib"));
        assert!(pre("https://h.example.com/g/lib.git").is_err());
        assert!(pre("https://h.example.com/gitlabx/g/lib.git").is_err());
        assert_eq!(pre("git@h.example.com:g/lib.git").as_deref(), Ok("g/lib"));
    }

    #[test]
    fn gitmodules_need_path_and_url() {
        let out = "submodule.a.path\nlib/a\0submodule.a.url\n../a.git\0submodule.b.path\nlib/b\0\
                   submodule.c.url\n../c\0submodule.x.y.path\nlib/xy\0submodule.x.y.url\n../xy\0submodule.a.update\n!rm -rf /\0";
        assert_eq!(
            crate::git::parse_gitmodules(out),
            vec![
                ("lib/a".to_string(), "../a.git".to_string()),
                ("lib/xy".to_string(), "../xy".to_string())
            ]
        );
    }
}

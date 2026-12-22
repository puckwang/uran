//! npm registry adapter。
//!
//! | 路徑 | 類型 |
//! |---|---|
//! | `/{name}`、`/@scope%2fname`、`/{name}/{version}` | metadata |
//! | `/{name}/-/{name}-{version}.tgz` | download |
//! | `/@scope/name/-/@scope/name-{version}.tgz` (檔名帶 scope，例如 GitLab) | download |
//! | `/-/...` (ping、search、audit) | other |

use url::Url;

use super::{Adapter, Ecosystem, Target, base_url, decode, join_under, suspicious, valid_name};

pub const DEFAULT_UPSTREAM: &str = "https://registry.npmjs.org/";

/// 名稱中英數字以外允許的符號
const NAME_CHARS: &str = "-._~";

pub struct Npm {
    base: Url,
}

impl Npm {
    pub fn new(upstream: Option<&str>) -> Result<Self, String> {
        Ok(Self {
            base: base_url(upstream.unwrap_or(DEFAULT_UPSTREAM))?,
        })
    }
}

impl Npm {
    /// upstream 之下的相對路徑，已解碼；可疑者回 `None`。
    fn rel(&self, url: &Url) -> Option<String> {
        let path = url.path();
        let rel = decode(
            path.strip_prefix(self.base.path())
                .unwrap_or(path.trim_start_matches('/')),
        );
        (!suspicious(&rel)).then_some(rel)
    }
}

/// `name[/rest]` 或 `@scope/name[/rest]` → (name, rest)
fn split_name(rel: &str) -> (&str, &str) {
    let skip = if rel.starts_with('@') {
        rel.find('/').map_or(rel.len(), |i| i + 1)
    } else {
        0
    };
    match rel[skip..].find('/') {
        Some(i) => (&rel[..skip + i], &rel[skip + i + 1..]),
        None => (rel, ""),
    }
}

fn valid_package(name: &str) -> bool {
    match name.strip_prefix('@').and_then(|s| s.split_once('/')) {
        Some((scope, pkg)) => valid_name(scope, NAME_CHARS) && valid_name(pkg, NAME_CHARS),
        None => valid_name(name, NAME_CHARS),
    }
}

impl Adapter for Npm {
    fn ecosystem(&self) -> Ecosystem {
        Ecosystem::Npm
    }

    fn upstream_url(&self, path: &str) -> Option<Url> {
        join_under(&self.base, path)
    }

    /// 名稱不合法、路徑可疑、tarball 檔名與套件不符時回 `other`，enforce 模式會拒絕。
    fn classify(&self, url: &Url) -> Target {
        let Some(rel) = self.rel(url) else {
            return Target::other();
        };
        let (name, rest) = split_name(&rel);
        if !valid_package(name) {
            return Target::other();
        }
        let Some(file) = rest.strip_prefix("-/") else {
            // `/{name}/{version}`：版本或 dist-tag，格式不合時不記錄
            let version = Some(rest).filter(|v| valid_name(v, "-.+"));
            return Target::metadata(name, version);
        };
        let short = name.rsplit('/').next().unwrap_or(name);
        let version = file
            .strip_suffix(".tgz")
            // 檔名是短名，或與路徑完全相同的 `@scope/name`
            .and_then(|f| f.strip_prefix(name).or_else(|| f.strip_prefix(short)))
            .and_then(|f| f.strip_prefix('-'))
            .filter(|v| valid_name(v, "-.+"));
        match version {
            Some(v) => Target::download(name, Some(v)),
            None => Target::other(),
        }
    }

    /// registry API：根路徑與 `-/` 開頭者，例如 ping、search。
    fn is_index(&self, url: &Url) -> bool {
        self.rel(url).is_some_and(|r| r.is_empty() || r.starts_with("-/"))
    }

    fn rewrites(&self) -> Vec<(String, String)> {
        vec![(self.base.to_string(), String::new())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::Kind;

    fn classify(path: &str) -> Target {
        let npm = Npm::new(None).unwrap();
        npm.classify(&npm.upstream_url(path).unwrap())
    }

    #[test]
    fn metadata() {
        assert_eq!(classify("react"), Target::metadata("react", None));
        assert_eq!(classify("@types%2fnode"), Target::metadata("@types/node", None));
        assert_eq!(classify("@types/node"), Target::metadata("@types/node", None));
        assert_eq!(classify("react/latest"), Target::metadata("react", Some("latest")));
        assert_eq!(classify("react/19.0.0"), Target::metadata("react", Some("19.0.0")));
        assert_eq!(classify("react/a%2fb"), Target::metadata("react", None));
    }

    #[test]
    fn download() {
        assert_eq!(
            classify("react/-/react-19.0.0.tgz"),
            Target::download("react", Some("19.0.0"))
        );
        assert_eq!(
            classify("@types/node/-/node-22.1.0-beta.1.tgz"),
            Target::download("@types/node", Some("22.1.0-beta.1"))
        );
    }

    /// 檔名帶 scope 的 tarball：scope 與名稱都要與路徑完全相同，版本規則不變
    #[test]
    fn scoped_file_names() {
        let ok = Target::download("@corp/ui", Some("1.0.0"));
        for path in [
            "@corp/ui/-/@corp/ui-1.0.0.tgz",
            "@corp%2fui/-/@corp%2Fui-1.0.0.tgz",
            "@corp/ui/-/%40corp/ui-1.0.0.tgz",
        ] {
            assert_eq!(classify(path), ok, "{path}");
        }
        for path in [
            "@corp/ui/-/@evil/ui-1.0.0.tgz",
            "@corp/ui/-/@corp/evil-1.0.0.tgz",
            "@corp/ui/-/@Corp/ui-1.0.0.tgz",
            "@corp/ui/-/@corp/UI-1.0.0.tgz",
            "@corp/ui/-/corp/ui-1.0.0.tgz",
            "@corp/ui/-/@corp/-/ui-1.0.0.tgz",
            "@corp/ui/-/@corp//ui-1.0.0.tgz",
            "@corp/ui/-/@corp/ui-.tgz",
            "@corp/ui/-/@corp/ui-1.0.0/evil-1.0.0.tgz",
            "@corp/ui/-/@corp/ui-1.0.0%2f..%2fevil-1.0.0.tgz",
            "@corp/ui/-/@corp%252fui-1.0.0.tgz",
            "@corp/ui/-/@corp%5cui-1.0.0.tgz",
            "@corp/ui/-/@corp/ui-1.0.0.tgz%3fx",
            "@corp/ui/-/@corp/ui-1.0.0.tgz/x",
            "@corp/ui/-/x/@corp/ui-1.0.0.tgz",
            "@corp/ui/-/@evil/@corp/ui-1.0.0.tgz",
            "ui/-/@corp/ui-1.0.0.tgz",
        ] {
            assert_eq!(classify(path).kind, Kind::Other, "{path}");
        }
    }

    #[test]
    fn names_keep_case() {
        // npm 上 JSONStream 與 jsonstream 是不同套件
        assert_eq!(Npm::new(None).unwrap().normalize("JSONStream"), "JSONStream");
    }

    #[test]
    fn other() {
        assert_eq!(classify("-/ping").kind, Kind::Other);
        assert_eq!(classify("-/v1/search?text=x").kind, Kind::Other);
    }

    #[test]
    fn rejects_ambiguous_paths() {
        for path in [
            "lodash%2f..%2f..%2fevil",
            "lodash%252fevil",
            ".hidden",
            "@scope",
            "lodash/-/evil-1.0.0.tgz",
            "lodash/-/lodash-.tgz",
        ] {
            assert_eq!(classify(path).kind, Kind::Other, "{path}");
        }
    }

    #[test]
    fn index_paths() {
        let npm = Npm::new(None).unwrap();
        let is_index = |p: &str| npm.is_index(&npm.upstream_url(p).unwrap());
        assert!(is_index(""));
        assert!(is_index("-/ping"));
        assert!(!is_index("react"));
        assert!(!is_index("lodash%2f..%2fevil"));
    }

    #[test]
    fn under_nexus_path() {
        let npm = Npm::new(Some("https://nexus.local/repository/npm")).unwrap();
        let url = npm.upstream_url("lodash/-/lodash-4.17.21.tgz").unwrap();
        assert_eq!(
            url.as_str(),
            "https://nexus.local/repository/npm/lodash/-/lodash-4.17.21.tgz"
        );
        assert_eq!(npm.classify(&url), Target::download("lodash", Some("4.17.21")));
    }
}

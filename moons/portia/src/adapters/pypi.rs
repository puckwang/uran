//! PyPI Simple API adapter (PEP 503 HTML、PEP 691 JSON)。
//!
//! 客戶端 index-url 設為 `{public}/pypi/simple/`；套件檔連結改寫成 `{public}/pypi/~/{host}/...`。
//! `/pypi/simple/` 對應 upstream，`/pypi/` 對應 upstream 的上一層目錄，
//! 只轉發套件檔，讓私有 index (Nexus、devpi) 的相對連結如 `../../packages/...` 也經過 proxy。
//!
//! | 路徑 | 類型 |
//! |---|---|
//! | `simple/{name}/` | metadata |
//! | 檔案主機上的 `*.whl`、`*.tar.gz`、`*.zip` | download |
//! | 檔案主機上的 `*.metadata` (PEP 658) | metadata |
//! | `simple/` (根索引) | other |

use url::Url;

use super::{Adapter, Ecosystem, Kind, Target, base_url, clean_path, decode, join_under, suspicious, valid_name};

pub const DEFAULT_UPSTREAM: &str = "https://pypi.org/simple/";
pub const DEFAULT_FILES_HOST: &str = "https://files.pythonhosted.org";

/// 名稱中英數字以外允許的符號 (PEP 508)
const NAME_CHARS: &str = "-._";
/// 版本中英數字以外允許的符號 (PEP 440)
const VERSION_CHARS: &str = "._+!";

pub struct Pypi {
    base: Url,
    /// `base` 的上一層目錄
    root: Url,
}

impl Pypi {
    pub fn new(upstream: Option<&str>) -> Result<Self, String> {
        let base = base_url(upstream.unwrap_or(DEFAULT_UPSTREAM))?;
        let root = base.join("..").map_err(|e| format!("invalid upstream {base}: {e}"))?;
        Ok(Self { base, root })
    }
}

impl Adapter for Pypi {
    fn ecosystem(&self) -> Ecosystem {
        Ecosystem::Pypi
    }

    fn upstream_url(&self, path: &str) -> Option<Url> {
        match path.strip_prefix("simple") {
            Some("") => Some(self.base.clone()),
            Some(rest) if rest.starts_with('/') => join_under(&self.base, &rest[1..]),
            // 只轉發套件檔，不開放上一層目錄的其他資源 (如 JSON API)
            _ => join_under(&self.root, path).filter(|u| clean_path(u) && self.classify(u).kind != Kind::Other),
        }
    }

    /// 名稱或版本不合法、路徑可疑時回 `other`，enforce 模式會拒絕。
    fn classify(&self, url: &Url) -> Target {
        if url.as_str().starts_with(self.base.as_str()) {
            let rel = decode(&url.path()[self.base.path().len().min(url.path().len())..]);
            // 只接受 `{name}` 或 `{name}/`
            let name = rel.strip_suffix('/').unwrap_or(&rel);
            return if !suspicious(&rel) && valid_name(name, NAME_CHARS) {
                Target::metadata(name, None)
            } else {
                Target::other()
            };
        }

        let file = decode(url.path_segments().and_then(|mut s| s.next_back()).unwrap_or_default());
        if suspicious(&file) || file.contains('/') {
            return Target::other();
        }
        let (dist, is_metadata) = match file.strip_suffix(".metadata") {
            Some(d) => (d, true),
            None => (file.as_str(), false),
        };
        let parsed = parse_filename(dist).filter(|(n, v)| valid_name(n, NAME_CHARS) && valid_name(v, VERSION_CHARS));
        match parsed {
            Some((name, ver)) if is_metadata => Target::metadata(name, Some(ver)),
            Some((name, ver)) => Target::download(name, Some(ver)),
            None => Target::other(),
        }
    }

    /// 只有根索引 `simple/` 是索引。
    fn is_index(&self, url: &Url) -> bool {
        url.as_str().starts_with(self.base.as_str()) && url.path() == self.base.path()
    }

    /// PEP 503：轉小寫，連續的 `-`、`_`、`.` 換成單一 `-`。
    fn normalize(&self, name: &str) -> String {
        let mut out = String::with_capacity(name.len());
        let mut sep = false;
        for c in name.chars() {
            if matches!(c, '-' | '_' | '.') {
                sep = true;
                continue;
            }
            if sep && !out.is_empty() {
                out.push('-');
            }
            sep = false;
            out.push(c.to_ascii_lowercase());
        }
        out
    }

    fn rewrites(&self) -> Vec<(String, String)> {
        vec![(self.base.to_string(), "simple/".to_string())]
    }

    fn default_hosts(&self) -> Vec<String> {
        vec![DEFAULT_FILES_HOST.to_string()]
    }
}

/// 從 wheel 或 sdist 檔名取出 (名稱, 版本)。
fn parse_filename(file: &str) -> Option<(&str, &str)> {
    if let Some(stem) = file.strip_suffix(".whl") {
        let mut parts = stem.split('-');
        return Some((parts.next()?, parts.next()?));
    }
    [".tar.gz", ".tar.bz2", ".tar.xz", ".tgz", ".zip"]
        .iter()
        .find_map(|ext| file.strip_suffix(ext))
        .and_then(|stem| stem.rsplit_once('-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_pep503() {
        let p = Pypi::new(None).unwrap();
        assert_eq!(p.normalize("Django"), "django");
        assert_eq!(p.normalize("zope.interface"), "zope-interface");
        assert_eq!(p.normalize("Foo__Bar-.baz"), "foo-bar-baz");
        assert_eq!(p.normalize("django-*"), "django-*");
    }

    #[test]
    fn simple_pages() {
        let p = Pypi::new(None).unwrap();
        let url = p.upstream_url("simple/django/").unwrap();
        assert_eq!(url.as_str(), "https://pypi.org/simple/django/");
        assert_eq!(p.classify(&url), Target::metadata("django", None));
        assert_eq!(p.classify(&p.upstream_url("simple/").unwrap()).kind, Kind::Other);
        assert!(p.upstream_url("pypi/django/json").is_none());
    }

    #[test]
    fn files() {
        let p = Pypi::new(None).unwrap();
        let f = |path: &str| p.classify(&Url::parse(&format!("{DEFAULT_FILES_HOST}/packages/ab/cd/{path}")).unwrap());
        assert_eq!(
            f("Django-5.0-py3-none-any.whl"),
            Target::download("Django", Some("5.0"))
        );
        assert_eq!(
            f("zope.interface-6.0.tar.gz"),
            Target::download("zope.interface", Some("6.0"))
        );
        assert_eq!(f("my-pkg-1.2.3.zip"), Target::download("my-pkg", Some("1.2.3")));
        assert_eq!(
            f("Django-5.0-py3-none-any.whl.metadata"),
            Target::metadata("Django", Some("5.0"))
        );
        assert_eq!(f("README").kind, Kind::Other);
        assert_eq!(f("evil%2f..%2fDjango-5.0-py3-none-any.whl").kind, Kind::Other);
        assert_eq!(f(".hidden-1.0.tar.gz").kind, Kind::Other);
    }

    #[test]
    fn rejects_ambiguous_simple_pages() {
        let p = Pypi::new(None).unwrap();
        for path in [
            "simple/django%2f..%2fevil/",
            "simple/django%252fevil/",
            "simple/-bad/",
            "simple/django/Django-5.0-py3-none-any.whl",
        ] {
            assert_eq!(p.classify(&p.upstream_url(path).unwrap()).kind, Kind::Other, "{path}");
        }
    }

    #[test]
    fn relative_file_links_map_to_parent_dir() {
        let p = Pypi::new(Some("https://nexus.local/repository/pypi/simple")).unwrap();
        let url = p.upstream_url("packages/foo/1.0/foo-1.0.tar.gz").unwrap();
        assert_eq!(
            url.as_str(),
            "https://nexus.local/repository/pypi/packages/foo/1.0/foo-1.0.tar.gz"
        );
        assert_eq!(p.classify(&url), Target::download("foo", Some("1.0")));
        assert!(p.upstream_url("pypi/foo/json").is_none());
        assert!(p.upstream_url("../npm/foo-1.0.tar.gz").is_none());
        assert!(p.upstream_url("packages/..%2f..%2fnpm/foo-1.0.tar.gz").is_none());
    }

    #[test]
    fn only_root_is_index() {
        let p = Pypi::new(None).unwrap();
        assert!(p.is_index(&p.upstream_url("simple/").unwrap()));
        assert!(!p.is_index(&p.upstream_url("simple/django/").unwrap()));
    }
}

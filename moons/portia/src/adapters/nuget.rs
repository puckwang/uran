//! NuGet V3 adapter。
//!
//! 客戶端 source 設為 `{public}/nuget/v3/index.json`；service index 內的各 resource 網址
//! 會被改寫成 `{public}/nuget/~/{host}/...`，之後的請求都經 host 轉發。
//!
//! | 路徑 (resource 之下) | 類型 |
//! |---|---|
//! | `*flatcontainer*/{id}/index.json` | metadata |
//! | `*flatcontainer*/{id}/{ver}/{id}.{ver}.nuspec` | metadata |
//! | `*flatcontainer*/{id}/{ver}/{id}.{ver}.nupkg` | download |
//! | `registration*/{id}/...` | metadata |
//! | 其他 (service index、search…) | other |

use url::Url;

use super::{Adapter, Ecosystem, Target, clean_path, decode, suspicious, valid_name};

pub const DEFAULT_UPSTREAM: &str = "https://api.nuget.org/v3/index.json";

/// 多個上游時 Portia 自己的路由 (`/nuget/` 之後)：service index、flat container、registration
pub const INDEX_ROUTE: &str = "v3/index.json";
pub const FLAT_ROUTE: &str = "v3/flat/";
pub const REGISTRATION_ROUTE: &str = "v3/registration/";

impl Nuget {
    /// 多個上游時的分類：`tail` 是 flat container 或 registration 之下的相對路徑 (與上游的網址結構無關)。
    pub fn classify_tail(&self, flat: bool, tail: &str) -> Target {
        let hive = if flat { "flatcontainer" } else { "registration" };
        match Url::parse(&format!("https://portia.invalid/{hive}/{tail}")) {
            Ok(url) => self.classify(&url),
            Err(_) => Target::other(),
        }
    }
}

/// 套件 ID 中英數字以外允許的符號
const ID_CHARS: &str = "-._";
/// 版本中英數字以外允許的符號 (SemVer 2.0)
const VERSION_CHARS: &str = "-.+";

pub struct Nuget {
    index: Url,
}

impl Nuget {
    pub fn new(upstream: Option<&str>) -> Result<Self, String> {
        let raw = upstream.unwrap_or(DEFAULT_UPSTREAM);
        let index = Url::parse(raw).map_err(|e| format!("invalid upstream {raw}: {e}"))?;
        Ok(Self { index })
    }
}

impl Adapter for Nuget {
    fn ecosystem(&self) -> Ecosystem {
        Ecosystem::Nuget
    }

    fn upstream_url(&self, path: &str) -> Option<Url> {
        (path == "v3/index.json").then(|| self.index.clone())
    }

    /// ID 或版本不合法、路徑可疑時回 `other`，enforce 模式只放行 JSON 索引。
    fn classify(&self, url: &Url) -> Target {
        let segs: Vec<String> = url.path_segments().map(|s| s.map(decode).collect()).unwrap_or_default();
        if segs.iter().any(|s| suspicious(s) || s.contains('/')) {
            return Target::other();
        }
        let segs: Vec<&str> = segs.iter().map(String::as_str).collect();
        let Some(i) = segs
            .iter()
            .position(|s| s.contains("flatcontainer") || s.starts_with("registration"))
        else {
            return Target::other();
        };
        let Some(id) = segs.get(i + 1).filter(|s| valid_name(s, ID_CHARS)) else {
            return Target::other();
        };
        let id = id.to_ascii_lowercase();

        // 只接受協定定義的路徑結構，其餘一律視為無法辨識
        if segs[i].contains("flatcontainer") {
            match &segs[i + 2..] {
                ["index.json"] => Target::metadata(&id, None),
                [ver, file] if valid_ver(ver) && file.eq_ignore_ascii_case(&format!("{id}.{ver}.nupkg")) => {
                    Target::download(&id, Some(*ver))
                }
                [ver, file] if valid_ver(ver) && file.eq_ignore_ascii_case(&format!("{id}.nuspec")) => {
                    Target::metadata(&id, Some(*ver))
                }
                _ => Target::other(),
            }
        } else {
            match &segs[i + 2..] {
                ["index.json"] => Target::metadata(&id, None),
                [file] => match file.strip_suffix(".json").filter(|v| valid_ver(v)) {
                    Some(ver) => Target::metadata(&id, Some(ver)),
                    None => Target::other(),
                },
                ["page", lo, hi] if valid_ver(lo) && hi.strip_suffix(".json").is_some_and(valid_ver) => {
                    Target::metadata(&id, None)
                }
                _ => Target::other(),
            }
        }
    }

    /// NuGet 套件 ID 不分大小寫。
    fn normalize(&self, name: &str) -> String {
        name.to_ascii_lowercase()
    }

    /// 套件檔只會是 `.nupkg`；JSON 文件與 search 是索引，例如 service index、漏洞資訊。
    /// 可疑路徑 (如 `..%2f`) 不算索引：上游可能解碼後跳出 hosts 的路徑前綴。
    fn is_index(&self, url: &Url) -> bool {
        let path = url.path();
        clean_path(url) && (path.ends_with(".json") || path.ends_with("/query") || path.ends_with("/autocomplete"))
    }

    fn rewrites(&self) -> Vec<(String, String)> {
        // 全部交給 Hosts (service index 所在主機已在 default_hosts)
        Vec::new()
    }

    /// nuget.org 的 resource 分散在整個主機，允許整個 origin；
    /// 其他來源 (Nexus、Artifactory 等) 只允許 service index 所在目錄，避免存取同主機的其他 repository。
    fn default_hosts(&self) -> Vec<String> {
        if self.index.host_str() == Some("api.nuget.org") {
            return vec![self.index.origin().ascii_serialization()];
        }
        let mut dir = self.index.clone();
        if let Ok(mut segs) = dir.path_segments_mut() {
            segs.pop();
        }
        vec![dir.to_string()]
    }
}

fn valid_ver(v: &str) -> bool {
    valid_name(v, VERSION_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::Kind;

    fn classify(url: &str) -> Target {
        Nuget::new(None).unwrap().classify(&Url::parse(url).unwrap())
    }

    #[test]
    fn flat_container() {
        let base = "https://api.nuget.org/v3-flatcontainer";
        assert_eq!(
            classify(&format!("{base}/newtonsoft.json/index.json")),
            Target::metadata("newtonsoft.json", None)
        );
        assert_eq!(
            classify(&format!("{base}/newtonsoft.json/13.0.1/newtonsoft.json.13.0.1.nupkg")),
            Target::download("newtonsoft.json", Some("13.0.1"))
        );
        assert_eq!(
            classify(&format!("{base}/newtonsoft.json/13.0.1/newtonsoft.json.nuspec")),
            Target::metadata("newtonsoft.json", Some("13.0.1"))
        );
    }

    #[test]
    fn registration() {
        let base = "https://api.nuget.org/v3/registration5-gz-semver2";
        assert_eq!(
            classify(&format!("{base}/Serilog/index.json")),
            Target::metadata("serilog", None)
        );
        assert_eq!(
            classify(&format!("{base}/serilog/4.0.0.json")),
            Target::metadata("serilog", Some("4.0.0"))
        );
        assert_eq!(
            classify(&format!("{base}/serilog/page/1.0.0/4.0.0.json")),
            Target::metadata("serilog", None)
        );
    }

    #[test]
    fn ids_ignore_case_and_json_is_index() {
        let n = Nuget::new(None).unwrap();
        assert_eq!(n.normalize("Newtonsoft.Json"), "newtonsoft.json");
        assert!(n.is_index(&Url::parse("https://api.nuget.org/v3/vulnerabilities/index.json").unwrap()));
        assert!(!n.is_index(&Url::parse("https://api.nuget.org/packages/x.1.0.0.nupkg").unwrap()));
    }

    #[test]
    fn rejects_unknown_structures() {
        let base = "https://api.nuget.org";
        for path in [
            "v3-flatcontainer/newtonsoft.json/13.0.1/payload.exe",
            "v3-flatcontainer/newtonsoft.json/13.0.1/extra/newtonsoft.json.13.0.1.nupkg",
            "v3/registration5-gz-semver2/serilog/evil.1.0.0.nupkg",
            "v3/registration5-gz-semver2/serilog/page/1.0.0/4.0.0.json/x",
        ] {
            assert_eq!(classify(&format!("{base}/{path}")).kind, Kind::Other, "{path}");
        }
    }

    #[test]
    fn private_feed_hosts_are_scoped_to_index_dir() {
        let n = Nuget::new(Some("https://nexus.local/repository/nuget/index.json")).unwrap();
        assert_eq!(
            n.default_hosts(),
            vec!["https://nexus.local/repository/nuget".to_string()]
        );
    }

    #[test]
    fn rejects_ambiguous_paths() {
        let base = "https://api.nuget.org/v3-flatcontainer";
        for path in [
            "evil%2f..%2fnewtonsoft.json/13.0.1/newtonsoft.json.13.0.1.nupkg",
            "newtonsoft.json/13.0.1/evil.13.0.1.nupkg",
            "newtonsoft.json/13.0.1%2f..%2f1.0/newtonsoft.json.13.0.1.nupkg",
            "-bad/1.0.0/-bad.1.0.0.nupkg",
        ] {
            assert_eq!(classify(&format!("{base}/{path}")).kind, Kind::Other, "{path}");
        }
    }

    #[test]
    fn other() {
        assert_eq!(classify("https://api.nuget.org/v3/index.json").kind, Kind::Other);
        assert_eq!(
            classify("https://azuresearch-usnc.nuget.org/query?q=x").kind,
            Kind::Other
        );
    }

    #[test]
    fn routes_and_hosts() {
        let n = Nuget::new(None).unwrap();
        assert_eq!(n.upstream_url("v3/index.json").unwrap().as_str(), DEFAULT_UPSTREAM);
        assert!(n.upstream_url("v3/other.json").is_none());
        assert_eq!(n.default_hosts(), vec!["https://api.nuget.org".to_string()]);
    }
}

//! 各生態系的 Adapter：負責「路徑 → 上游網址」「辨識套件與版本」「名稱正規化」「回應內網址改寫」。
//! 轉發、決策、稽核等共通流程在 `proxy`。

pub mod npm;
pub mod nuget;
pub mod pypi;

use serde::Serialize;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ecosystem {
    Npm,
    Nuget,
    Pypi,
}

impl Ecosystem {
    /// 也是路由前綴：`/npm/`、`/nuget/`、`/pypi/`
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Nuget => "nuget",
            Self::Pypi => "pypi",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// 套件 metadata (版本清單、manifest…)
    Metadata,
    /// 套件檔本體
    Download,
    /// 非特定套件 (service index、search…)
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub kind: Kind,
    pub package: Option<String>,
    pub version: Option<String>,
}

impl Target {
    pub fn other() -> Self {
        Self {
            kind: Kind::Other,
            package: None,
            version: None,
        }
    }

    pub fn metadata(package: &str, version: Option<&str>) -> Self {
        Self {
            kind: Kind::Metadata,
            package: Some(package.to_string()),
            version: version.map(str::to_string),
        }
    }

    pub fn download(package: &str, version: Option<&str>) -> Self {
        Self {
            kind: Kind::Download,
            package: Some(package.to_string()),
            version: version.map(str::to_string),
        }
    }
}

pub trait Adapter: Send + Sync {
    fn ecosystem(&self) -> Ecosystem;

    /// `/{eco}/` 之後的路徑 → 上游網址。不認得則回 `None`。
    fn upstream_url(&self, path: &str) -> Option<Url>;

    /// 從上游網址辨識套件與版本。
    fn classify(&self, url: &Url) -> Target;

    /// 白名單比對前的名稱正規化。預設不轉換 (npm 名稱區分大小寫)。
    fn normalize(&self, name: &str) -> String {
        name.to_string()
    }

    /// 無法辨識套件的請求是否為已知的非套件資源，例如索引、ping。
    /// 回 `false` 時，enforce 模式會拒絕該請求。
    fn is_index(&self, _url: &Url) -> bool {
        false
    }

    /// 回應內容的網址改寫規則：(上游前綴, `/{eco}/` 之後的路徑)。
    fn rewrites(&self) -> Vec<(String, String)>;

    /// 設定檔未指定 `hosts` 時的預設額外主機。
    fn default_hosts(&self) -> Vec<String> {
        Vec::new()
    }
}

/// 允許經 `/{eco}/~/{host}/...` 轉發的上游位置，可限定路徑前綴。
#[derive(Debug, Default)]
pub struct Hosts(Vec<Host>);

#[derive(Debug)]
struct Host {
    /// 路由用的 `host[:port]`
    key: String,
    /// `scheme://host[:port]/`
    origin: String,
    /// 允許的範圍，`scheme://host[:port]/prefix/`；未指定路徑時等於 `origin`
    base: String,
}

impl Hosts {
    /// 接受 `files.pythonhosted.org`、完整 origin 或帶路徑前綴的網址。
    /// 例：`https://nexus.local/repository/nuget/` 只允許該 repository 之下的路徑。
    pub fn parse(list: &[String]) -> Result<Self, String> {
        let mut hosts: Vec<Host> = Vec::new();
        for item in list {
            let raw = if item.contains("://") {
                item.clone()
            } else {
                format!("https://{item}")
            };
            let url = base_url(&raw).map_err(|_| format!("invalid host {item}"))?;
            let host = url.host_str().ok_or_else(|| format!("invalid host {item}"))?;
            let key = match url.port() {
                Some(p) => format!("{host}:{p}"),
                None => host.to_string(),
            };
            let origin = format!("{}://{key}/", url.scheme());
            let base = format!("{}://{key}{}", url.scheme(), url.path());
            if !hosts.iter().any(|h| h.base == base) {
                hosts.push(Host { key, origin, base });
            }
        }
        Ok(Self(hosts))
    }

    /// `~/` 之後的路徑 (`host/path...`) → 上游網址；必須落在某個允許的範圍內。
    pub fn resolve(&self, rest: &str) -> Option<Url> {
        let (key, path) = rest.split_once('/').unwrap_or((rest, ""));
        self.0.iter().filter(|h| h.key.eq_ignore_ascii_case(key)).find_map(|h| {
            let url = Url::parse(&format!("{}{path}", h.origin)).ok()?;
            url.as_str().starts_with(h.base.as_str()).then_some(url)
        })
    }

    /// 回應內網址改寫規則：(允許範圍, `~/{host}/prefix/`)。
    pub fn rewrites(&self) -> Vec<(String, String)> {
        self.0
            .iter()
            .map(|h| (h.base.clone(), format!("~/{}/{}", h.key, &h.base[h.origin.len()..])))
            .collect()
    }
}

/// 網址指向公有 registry 上哪個套件的 metadata (名稱已正規化)；不是公有 registry 或辨識不出時回 `None`。
/// host 必須完全相等，只接受 https 與預設的 port，不含帳密。
pub(crate) fn public_package(eco: Ecosystem, url: &Url) -> Option<String> {
    let (host, adapter): (&str, Box<dyn Adapter>) = match eco {
        Ecosystem::Npm => ("registry.npmjs.org", Box::new(npm::Npm::new(None).ok()?)),
        Ecosystem::Nuget => ("api.nuget.org", Box::new(nuget::Nuget::new(None).ok()?)),
        Ecosystem::Pypi => return None,
    };
    let public = url.scheme() == "https"
        && url.host_str() == Some(host)
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none();
    let target = public.then(|| adapter.classify(url))?;
    let package = target.package.filter(|_| target.kind == Kind::Metadata)?;
    Some(adapter.normalize(&package))
}

/// 解析上游網址，必要時補上結尾 `/`。
pub(crate) fn base_url(raw: &str) -> Result<Url, String> {
    let mut url = Url::parse(raw).map_err(|e| format!("invalid upstream {raw}: {e}"))?;
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

/// `base` + `path`，且結果必須仍在 `base` 之下 (防 `../`)。
pub(crate) fn join_under(base: &Url, path: &str) -> Option<Url> {
    let url = Url::parse(&format!("{base}{path}")).ok()?;
    url.as_str().starts_with(base.as_str()).then_some(url)
}

pub(crate) fn decode(s: &str) -> String {
    percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned()
}

/// 解碼後仍含 `..`、`%`、`\\` 者視為可疑。
/// 上游可能再解碼一次或正規化路徑，導致 Portia 與上游認定的套件不同。
pub(crate) fn suspicious(decoded: &str) -> bool {
    decoded.contains("..") || decoded.contains('%') || decoded.contains('\\')
}

/// 每個路徑段解碼後都不可疑，且不含編碼過的 `/`。
pub(crate) fn clean_path(url: &Url) -> bool {
    url.path_segments().is_some_and(|mut segs| {
        segs.all(|seg| {
            let d = decode(seg);
            !suspicious(&d) && !d.contains('/')
        })
    })
}

/// 名稱須以英數字開頭，只含英數字與 `extra` 中的符號，且不含 `..`。
pub(crate) fn valid_name(name: &str, extra: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && !name.contains("..")
        && name.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_resolve_and_rewrite() {
        let h = Hosts::parse(&["files.pythonhosted.org".into(), "http://127.0.0.1:9000".into()]).unwrap();
        assert_eq!(
            h.resolve("files.pythonhosted.org/packages/a/b.whl").unwrap().as_str(),
            "https://files.pythonhosted.org/packages/a/b.whl"
        );
        assert_eq!(
            h.resolve("127.0.0.1:9000/x").unwrap().as_str(),
            "http://127.0.0.1:9000/x"
        );
        assert!(h.resolve("evil.example.com/x").is_none());
        assert!(
            h.resolve("files.pythonhosted.org/../../x")
                .is_some_and(|u| u.host_str() == Some("files.pythonhosted.org"))
        );
        assert_eq!(
            h.rewrites()[0],
            (
                "https://files.pythonhosted.org/".to_string(),
                "~/files.pythonhosted.org/".to_string()
            )
        );
    }

    #[test]
    fn hosts_respect_path_prefix() {
        let h = Hosts::parse(&["https://nexus.local/repository/nuget".into()]).unwrap();
        assert!(h.resolve("nexus.local/repository/nuget/v3/index.json").is_some());
        assert!(h.resolve("nexus.local/repository/raw/evil.exe").is_none());
        assert!(h.resolve("nexus.local/repository/nuget/../raw/evil.exe").is_none());
        assert_eq!(
            h.rewrites()[0],
            (
                "https://nexus.local/repository/nuget/".to_string(),
                "~/nexus.local/repository/nuget/".to_string()
            )
        );
    }

    /// 繞過：相似的 host、其他 scheme 與 port、帳密、路徑穿越、套件檔與索引都不算公有 registry 的套件
    #[test]
    fn public_packages_are_recognized_strictly() {
        let of = |eco, u: &str| public_package(eco, &Url::parse(u).unwrap());
        let npm = |u: &str| of(Ecosystem::Npm, u);
        assert_eq!(npm("https://registry.npmjs.org/react").as_deref(), Some("react"));
        assert_eq!(npm("https://REGISTRY.npmjs.org:443/react").as_deref(), Some("react"));
        for scoped in ["@corp/ui", "@corp%2fui", "%40corp%2Fui"] {
            let url = format!("https://registry.npmjs.org/{scoped}");
            assert_eq!(npm(&url).as_deref(), Some("@corp/ui"), "{url}");
        }
        assert_eq!(
            npm("https://registry.npmjs.org/JSONStream").as_deref(),
            Some("JSONStream")
        );
        for bad in [
            "http://registry.npmjs.org/react",
            "https://registry.npmjs.org:8443/react",
            "https://registry.npmjs.org.evil.example/react",
            "https://registry.npmjs.org./react",
            "https://evil.example/registry.npmjs.org/react",
            "https://registry.npmjs.org@evil.example/react",
            "https://u:p@registry.npmjs.org/react",
            "https://xregistry.npmjs.org/react",
            "https://npmjs.org/react",
            "https://api.nuget.org/react",
            "https://registry.npmjs.org/",
            "https://registry.npmjs.org/-/ping",
            "https://registry.npmjs.org/react/-/react-1.0.0.tgz",
            "https://registry.npmjs.org/react%2f..%2fevil",
            "https://registry.npmjs.org/%252e%252e/react",
        ] {
            assert_eq!(npm(bad), None, "{bad}");
        }
        let nuget = |u: &str| of(Ecosystem::Nuget, u);
        assert_eq!(
            nuget("https://api.nuget.org/v3-flatcontainer/Serilog/index.json").as_deref(),
            Some("serilog")
        );
        assert_eq!(nuget("https://api.nuget.org/v3/index.json"), None);
        assert_eq!(
            nuget("https://registry.npmjs.org/v3-flatcontainer/serilog/index.json"),
            None
        );
        assert_eq!(of(Ecosystem::Pypi, "https://pypi.org/simple/django/"), None);
    }

    #[test]
    fn name_validation() {
        assert!(valid_name("react-dom", "-._~"));
        assert!(!valid_name(".hidden", "-._~"));
        assert!(!valid_name("a/b", "-._~"));
        assert!(!valid_name("a..b", "-._~"));
        assert!(!valid_name("", "-._~"));
        assert!(suspicious("lodash/../evil"));
        assert!(suspicious("lodash%2fevil"));
        assert!(suspicious("a\\b"));
        assert!(!suspicious("@types/node"));
    }

    #[test]
    fn join_stays_under_base() {
        let base = base_url("https://nexus.local/repository/npm").unwrap();
        assert_eq!(base.as_str(), "https://nexus.local/repository/npm/");
        assert!(join_under(&base, "react").is_some());
        assert!(join_under(&base, "../other/react").is_none());
    }
}

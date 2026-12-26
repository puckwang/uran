//! 向公開的 registry 與 deps.dev 查一個套件版本。
//!
//! 主機寫死在 [`Endpoints::default`]，不跟隨 redirect，回應有大小上限。只送出套件名稱與版本；
//! 私有套件由上層 (`scan.rs`) 先濾掉。查不到與查詢失敗分開回報，失敗不當成通過。

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Semaphore;

use crate::lockfile::Eco;

const TIMEOUT: Duration = Duration::from_secs(15);
/// npm 的完整 metadata (熱門套件約 20 MB)；其他回應遠小於此
const MAX_BODY: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Endpoints {
    pub npm: String,
    pub pypi: String,
    pub nuget: String,
    pub depsdev: String,
    pub osv: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            npm: "https://registry.npmjs.org".into(),
            pypi: "https://pypi.org".into(),
            nuget: "https://api.nuget.org".into(),
            depsdev: "https://api.deps.dev".into(),
            osv: "https://osv-vulnerabilities.storage.googleapis.com".into(),
        }
    }
}

/// 一個版本查到的資料。`None` 是查不到
#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// registry 上沒有這個版本
    pub missing: bool,
    /// 發佈時間 (RFC 3339)
    pub published: Option<String>,
    pub licenses: Vec<String>,
    /// 安裝時會執行的內容：npm 的 script 名稱與指令，PyPI 是「只有原始碼」
    pub scripts: Vec<String>,
    /// registry 公布的雜湊值 (npm `sha512-…`、PyPI `sha256:…`)
    pub hashes: BTreeSet<String>,
    pub repo: Option<String>,
    /// deps.dev 確認過套件與 repo 的關聯
    pub repo_verified: bool,
    /// 沒查成的原因
    pub failed: Vec<String>,
}

pub struct Lookup {
    client: Client,
    pub at: Endpoints,
    /// 是否查 deps.dev (`sca.lookup`)
    pub depsdev: bool,
    /// 同時下載幾份 npm 的完整 metadata (一份可達 [`MAX_BODY`])
    full: Semaphore,
}

/// npm 完整 metadata 中要用的部分：其他欄位不留在記憶體
#[derive(Default, Deserialize)]
struct Npm {
    #[serde(default)]
    time: BTreeMap<String, Value>,
    #[serde(default, rename = "dist-tags")]
    tags: BTreeMap<String, Value>,
}

/// NuGet 存放時用的寫法：至少三段、去掉第四段的 0、開頭的 0 與 `+` 之後的部分
pub fn nuget_version(raw: &str) -> String {
    let raw = raw.split('+').next().unwrap_or(raw).to_ascii_lowercase();
    let (core, pre) = raw.split_once('-').map_or((raw.as_str(), None), |(c, p)| (c, Some(p)));
    let mut parts: Vec<&str> = core.split('.').collect();
    if !parts
        .iter()
        .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return raw;
    }
    for p in &mut parts {
        *p = match p.trim_start_matches('0') {
            "" => "0",
            p => p,
        };
    }
    while parts.len() < 3 {
        parts.push("0");
    }
    if parts.len() == 4 && parts[3] == "0" {
        parts.pop();
    }
    let pre = pre.map_or(String::new(), |p| format!("-{p}"));
    format!("{}{pre}", parts.join("."))
}

enum Reply {
    Found(Value),
    Missing,
}

/// 路徑的一段：只留 unreserved 字元，其餘編碼
fn enc(s: &str) -> String {
    s.bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
        out
    })
}

/// 名稱與版本可以放進網址：不是 `.`、`..`，長度合理，沒有空白與控制字元
pub fn sane(s: &str) -> bool {
    (1..=214).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_graphic() && !b"\\?#%<>\"'`".contains(&b))
        && s.split('/').all(|p| !matches!(p, "" | "." | ".."))
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str())
        .map(str::to_string)
        .collect()
}

/// `git+https://github.com/a/b.git` 等寫法 → `github.com/a/b`；只認得公開的 host
pub fn repo_id(raw: &str) -> Option<String> {
    let s = raw.trim().trim_start_matches("git+");
    let s = ["https://", "http://", "git://", "ssh://git@", "git@"]
        .iter()
        .find_map(|p| s.strip_prefix(p))
        .or_else(|| s.strip_prefix("github:"))
        .unwrap_or(s);
    let s = if raw.starts_with("github:") || (!s.contains('.') && s.matches('/').count() == 1) {
        format!("github.com/{s}")
    } else {
        s.replacen(':', "/", 1)
    };
    let mut parts = s.split(['/', '#', '?']);
    let host = parts.next()?.trim_start_matches("www.").to_ascii_lowercase();
    if !matches!(host.as_str(), "github.com" | "gitlab.com" | "bitbucket.org") {
        return None;
    }
    let (owner, name) = (parts.next()?, parts.next()?);
    let name = name.strip_suffix(".git").unwrap_or(name);
    let ok = |s: &str| {
        !s.is_empty() && !s.starts_with('.') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    (ok(owner) && ok(name)).then(|| format!("{host}/{owner}/{name}"))
}

/// nuspec 是 XML：取一個元素的文字或屬性
fn xml<'a>(doc: &'a str, tag: &str) -> Option<(&'a str, &'a str)> {
    let open = format!("<{tag}");
    let rest = doc
        .match_indices(&open)
        .map(|(i, _)| &doc[i + open.len()..])
        .find(|r| r.starts_with([' ', '>', '\t', '\r', '\n']))?;
    let end = rest.find('>')?;
    let body = rest[end + 1..].split("</").next().unwrap_or_default();
    Some((&rest[..end], body.trim()))
}

fn system(eco: Eco) -> &'static str {
    match eco {
        Eco::Npm => "NPM",
        Eco::Pypi => "PYPI",
        Eco::Nuget => "NUGET",
        Eco::Cargo => "CARGO",
    }
}

/// proto3 JSON 的 int64 是字串
fn int(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}

impl Lookup {
    pub fn new(at: Endpoints, depsdev: bool) -> Result<Self, String> {
        let client = client().timeout(TIMEOUT).build().map_err(|e| e.to_string())?;
        Ok(Self {
            client,
            at,
            depsdev,
            full: Semaphore::new(3),
        })
    }

    async fn npm(&self, name: &str) -> Result<Option<Npm>, String> {
        let _slot = self.full.acquire().await.map_err(|e| e.to_string())?;
        let Some(body) = self.bytes(&format!("{}/{}", self.at.npm, enc(name))).await? else {
            return Ok(None);
        };
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|_| "response is not JSON".into())
    }

    async fn bytes(&self, url: &str) -> Result<Option<Vec<u8>>, String> {
        let host = url.split('/').nth(2).unwrap_or_default().to_string();
        let fail = |why: String| format!("{host}: {why}");
        let mut res = self.client.get(url).send().await.map_err(|e| fail(reason(&e)))?;
        match res.status() {
            StatusCode::OK => {}
            StatusCode::NOT_FOUND | StatusCode::GONE => return Ok(None),
            s => return Err(fail(format!("HTTP {}", s.as_u16()))),
        }
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(|e| fail(reason(&e)))? {
            if body.len() + chunk.len() > MAX_BODY {
                return Err(fail("response too large".into()));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Some(body))
    }

    async fn json(&self, url: &str) -> Result<Reply, String> {
        let Some(body) = self.bytes(url).await? else {
            return Ok(Reply::Missing);
        };
        serde_json::from_slice(&body)
            .map(Reply::Found)
            .map_err(|_| "response is not JSON".into())
    }

    /// 一個版本的全部資料：先問 registry，再以 deps.dev 補授權與發佈時間
    pub async fn version(&self, eco: Eco, name: &str, version: &str) -> Facts {
        let mut f = Facts::default();
        if !sane(name) || !sane(version) {
            f.failed.push("name or version is malformed".into());
            return f;
        }
        let version = &match eco {
            Eco::Nuget => nuget_version(version),
            _ => version.to_string(),
        };
        let (registry, depsdev) = tokio::join!(self.registry(eco, name, version), self.deps_dev(eco, name, version));
        match registry {
            Ok(r) => f = r,
            Err(e) => f.failed.push(e),
        }
        match depsdev {
            Ok(Some(d)) => {
                f.published = f.published.or(d.published);
                if !d.licenses.is_empty() {
                    f.licenses = pick_licenses(d.licenses, f.licenses);
                }
                if d.repo.is_some() {
                    (f.repo, f.repo_verified) = (d.repo, d.repo_verified);
                }
            }
            // crates.io 只有 deps.dev 可查：剛發佈的版本還沒收錄，不能當成沒問題
            Ok(None) if eco == Eco::Cargo => f
                .failed
                .push("deps.dev has no record of this version (it may be very new)".into()),
            Ok(None) => {}
            Err(e) => f.failed.push(e),
        }
        // npm 的單一版本沒有發佈時間，deps.dev 也還沒收錄時才下載完整的 metadata
        if eco == Eco::Npm && f.published.is_none() && !f.missing {
            match self.npm(name).await {
                Ok(Some(doc)) => f.published = doc.time.get(version).and_then(Value::as_str).map(str::to_string),
                Ok(None) => {}
                Err(e) => f.failed.push(e),
            }
        }
        f
    }

    async fn registry(&self, eco: Eco, name: &str, version: &str) -> Result<Facts, String> {
        let missing = Facts {
            missing: true,
            ..Facts::default()
        };
        let mut f = Facts::default();
        match eco {
            Eco::Npm => {
                let Reply::Found(doc) = self
                    .json(&format!("{}/{}/{}", self.at.npm, enc(name), enc(version)))
                    .await?
                else {
                    return Ok(missing);
                };
                f.licenses = npm_license(&doc);
                f.repo = doc["repository"]
                    .as_str()
                    .or(doc["repository"]["url"].as_str())
                    .and_then(repo_id);
                f.hashes = doc["dist"]["integrity"]
                    .as_str()
                    .unwrap_or_default()
                    .split(' ')
                    .map(str::to_string)
                    .collect();
                for s in ["preinstall", "install", "postinstall"] {
                    if let Some(cmd) = doc["scripts"][s].as_str().filter(|c| !c.trim().is_empty()) {
                        f.scripts.push(format!("{s}: {cmd}"));
                    }
                }
            }
            Eco::Pypi => {
                let Reply::Found(doc) = self
                    .json(&format!("{}/pypi/{}/{}/json", self.at.pypi, enc(name), enc(version)))
                    .await?
                else {
                    return Ok(missing);
                };
                let info = &doc["info"];
                let classifiers: Vec<String> = strings(&info["classifiers"])
                    .into_iter()
                    .filter(|c| c.starts_with("License ::"))
                    .collect();
                let field = |k: &str| {
                    info[k]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                };
                f.licenses = match (field("license_expression"), classifiers.is_empty()) {
                    (Some(l), _) => vec![l],
                    (None, false) => classifiers,
                    // 有人把授權全文放進來
                    (None, true) => field("license").map(|l| clip(&l, 200)).into_iter().collect(),
                };
                f.repo = info["project_urls"]
                    .as_object()
                    .into_iter()
                    .flat_map(|m| m.values())
                    .chain([&info["home_page"]])
                    .find_map(|u| repo_id(u.as_str()?));
                let files = doc["urls"].as_array().cloned().unwrap_or_default();
                f.missing = files.is_empty();
                f.published = files
                    .iter()
                    .filter_map(|u| u["upload_time_iso_8601"].as_str())
                    .min()
                    .map(str::to_string);
                f.hashes = files
                    .iter()
                    .filter_map(|u| u["digests"]["sha256"].as_str())
                    .map(|h| format!("sha256:{h}"))
                    .collect();
                if !files.is_empty() && files.iter().all(|u| u["packagetype"] == "sdist") {
                    f.scripts
                        .push("setup.py: no wheel, building from source runs its code".into());
                }
            }
            Eco::Nuget => {
                let (id, version) = (enc(&name.to_ascii_lowercase()), enc(version));
                let base = &self.at.nuget;
                let (leaf, spec) = tokio::join!(
                    self.json_opt(format!("{base}/v3/registration5-gz-semver2/{id}/{version}.json")),
                    self.bytes_opt(format!("{base}/v3-flatcontainer/{id}/{version}/{id}.nuspec")),
                );
                let Some(spec) = spec? else { return Ok(missing) };
                let spec = String::from_utf8_lossy(&spec);
                if let Some((attrs, body)) = xml(&spec, "license") {
                    f.licenses = vec![if attrs.contains("\"file\"") {
                        "see license file".into()
                    } else {
                        clip(body, 200)
                    }];
                }
                f.repo = xml(&spec, "repository")
                    .and_then(|(attrs, _)| attrs.split_once("url=\"")?.1.split('"').next())
                    .and_then(repo_id)
                    .or_else(|| xml(&spec, "projectUrl").and_then(|(_, u)| repo_id(u)));
                // 取消上架的版本，時間是 1900 年
                f.published = leaf?
                    .and_then(|l| l["published"].as_str().map(str::to_string))
                    .filter(|p| !p.starts_with("1900"));
            }
            // crates.io 不在白名單內：只用 deps.dev
            Eco::Cargo => {}
        }
        Ok(f)
    }

    async fn json_opt(&self, url: String) -> Result<Option<Value>, String> {
        Ok(match self.json(&url).await? {
            Reply::Found(v) => Some(v),
            Reply::Missing => None,
        })
    }

    async fn bytes_opt(&self, url: String) -> Result<Option<Vec<u8>>, String> {
        self.bytes(&url).await
    }

    fn package_url(&self, eco: Eco, name: &str) -> String {
        format!("{}/v3/systems/{}/packages/{}", self.at.depsdev, system(eco), enc(name))
    }

    async fn deps_dev(&self, eco: Eco, name: &str, version: &str) -> Result<Option<Facts>, String> {
        if !self.depsdev {
            return Ok(None);
        }
        let url = format!("{}/versions/{}", self.package_url(eco, name), enc(version));
        let Some(doc) = self.json_opt(url).await? else {
            return Ok(None);
        };
        let related = doc["relatedProjects"].as_array().cloned().unwrap_or_default();
        let source = related.iter().find(|p| p["relationType"] == "SOURCE_REPO");
        Ok(Some(Facts {
            published: doc["publishedAt"].as_str().map(str::to_string),
            licenses: strings(&doc["licenses"]),
            repo: source.and_then(|p| repo_id(p["projectKey"]["id"].as_str()?)),
            // 其他值 (`UNVERIFIED_METADATA` 等) 是套件作者自己填的
            repo_verified: source.is_some_and(|p| {
                p["relationProvenance"]
                    .as_str()
                    .is_some_and(|r| r.ends_with("_ATTESTATION"))
            }),
            ..Facts::default()
        }))
    }

    /// 下載數：(數量, 是否為近 30 天)。NuGet、Cargo 只有累計
    pub async fn downloads(&self, eco: Eco, name: &str) -> Result<Option<(u64, bool)>, String> {
        if !self.depsdev {
            return Ok(None);
        }
        let Some(doc) = self
            .json_opt(format!("{}:downloadStats", self.package_url(eco, name)))
            .await?
        else {
            return Ok(None);
        };
        Ok(int(&doc["downloads30Days"])
            .map(|n| (n, true))
            .or(int(&doc["totalDownloads"]).map(|n| (n, false))))
    }

    /// deps.dev 記錄的版本：(最新版, 第一次發佈的時間)
    pub async fn package(&self, eco: Eco, name: &str) -> Result<Option<(Option<String>, Option<String>)>, String> {
        if eco == Eco::Npm {
            let of = |m: &BTreeMap<String, Value>, k: &str| m.get(k).and_then(Value::as_str).map(str::to_string);
            let doc = self.npm(name).await?;
            return Ok(doc.map(|d| (of(&d.tags, "latest"), of(&d.time, "created"))));
        }
        if self.depsdev
            && let Some(doc) = self.json_opt(self.package_url(eco, name)).await?
        {
            let versions = doc["versions"].as_array().cloned().unwrap_or_default();
            let first = versions
                .iter()
                .filter_map(|v| v["publishedAt"].as_str())
                .min()
                .map(str::to_string);
            let latest = versions
                .iter()
                .find(|v| v["isDefault"] == true)
                .and_then(|v| v["versionKey"]["version"].as_str())
                .map(str::to_string);
            if latest.is_some() {
                return Ok(Some((latest, first)));
            }
        }
        // deps.dev 還沒收錄，或關閉查詢
        match eco {
            Eco::Pypi => {
                let doc = self
                    .json_opt(format!("{}/pypi/{}/json", self.at.pypi, enc(name)))
                    .await?;
                Ok(doc.map(|d| {
                    let times = d["releases"].as_object().into_iter().flat_map(|r| r.values());
                    let first = times
                        .flat_map(|files| files.as_array().into_iter().flatten())
                        .filter_map(|f| f["upload_time_iso_8601"].as_str())
                        .min();
                    (
                        d["info"]["version"].as_str().map(str::to_string),
                        first.map(str::to_string),
                    )
                }))
            }
            Eco::Nuget => {
                let id = enc(&name.to_ascii_lowercase());
                let doc = self
                    .json_opt(format!("{}/v3-flatcontainer/{id}/index.json", self.at.nuget))
                    .await?;
                Ok(doc.map(|d| {
                    let versions = strings(&d["versions"]);
                    let latest = versions
                        .iter()
                        .rev()
                        .find(|v| !v.contains('-'))
                        .or(versions.last())
                        .cloned();
                    (latest, None)
                }))
            }
            Eco::Npm | Eco::Cargo => Ok(None),
        }
    }

    pub async fn stars(&self, repo: &str) -> Result<Option<u64>, String> {
        if !self.depsdev {
            return Ok(None);
        }
        Ok(self
            .json_opt(format!("{}/v3/projects/{}", self.at.depsdev, enc(repo)))
            .await?
            .and_then(|d| int(&d["starsCount"])))
    }
}

/// 不跟隨 redirect；proxy 由環境變數 `HTTPS_PROXY` 設定 (egress-cressida)
pub fn client() -> reqwest::ClientBuilder {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .user_agent("cressida")
}

fn reason(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "timed out"
    } else {
        "connection failed"
    }
    .to_string()
}

fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// `license` 欄位有三種寫法：字串、`{type}`、`licenses` 陣列
fn npm_license(doc: &Value) -> Vec<String> {
    let one = |v: &Value| v.as_str().or(v["type"].as_str()).map(|s| clip(s, 200));
    let list = doc["licenses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(one)
        .collect::<Vec<_>>();
    one(&doc["license"]).map(|l| vec![l]).unwrap_or(list)
}

/// deps.dev 與 registry 不同時用較嚴的；deps.dev 只寫 `non-standard` 時用 registry 的原文
fn pick_licenses(depsdev: Vec<String>, registry: Vec<String>) -> Vec<String> {
    use crate::license::{Class, strictest};
    let (a, b) = (strictest(&depsdev), strictest(&registry));
    if registry.is_empty() || (b == Class::Unknown && a != Class::Unknown) || (a != Class::Unknown && a >= b) {
        depsdev
    } else {
        registry
    }
}

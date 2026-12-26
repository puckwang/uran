//! lockfile 的細節：下載來源、雜湊值、安裝腳本、授權與相依關係。
//!
//! 套件清單以 OSV-Scanner 為主 (`scanner.rs`)，這裡補它不提供的欄位。檔案來自不可信的 repo：
//! 讀不懂的部分略過，讀不懂整個檔案時回傳錯誤，由上層標成「沒有檢查」。

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use reqwest::Url;
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum Eco {
    #[serde(rename = "npm")]
    Npm,
    #[serde(rename = "PyPI")]
    Pypi,
    #[serde(rename = "NuGet")]
    Nuget,
    #[serde(rename = "crates.io")]
    Cargo,
}

impl Eco {
    pub const ALL: [Eco; 4] = [Eco::Npm, Eco::Pypi, Eco::Nuget, Eco::Cargo];

    /// OSV 的名稱，也是漏洞資料的目錄名稱
    pub fn osv(self) -> &'static str {
        match self {
            Eco::Npm => "npm",
            Eco::Pypi => "PyPI",
            Eco::Nuget => "NuGet",
            Eco::Cargo => "crates.io",
        }
    }

    pub fn from_osv(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.osv().eq_ignore_ascii_case(name))
    }

    /// 比對用的名稱：PyPI 不分大小寫與 `-_.`，NuGet 不分大小寫
    pub fn key(self, name: &str) -> String {
        match self {
            Eco::Pypi => {
                let mut out = String::with_capacity(name.len());
                for c in name.chars() {
                    if !matches!(c, '-' | '_' | '.') {
                        out.push(c.to_ascii_lowercase());
                    } else if !out.ends_with('-') {
                        out.push('-');
                    }
                }
                out
            }
            Eco::Nuget => name.to_ascii_lowercase(),
            Eco::Npm | Eco::Cargo => name.to_string(),
        }
    }

    /// 使用者填的名稱 (可含 `*`)，與 [`Eco::key`] 同樣的寫法
    pub fn key_pattern(self, pattern: &str) -> String {
        pattern.split('*').map(|p| self.key(p)).collect::<Vec<_>>().join("*")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    PackageLock,
    Yarn,
    Pnpm,
    Bun,
    Cargo,
    Uv,
    Poetry,
    Pdm,
    Pipfile,
    Requirements,
    NugetLock,
    /// `*.csproj`、`Directory.Packages.props`、`packages.config`：只有寫明版本的直接相依
    NugetXml,
}

impl Kind {
    /// 依檔名判斷；不是認得的 lockfile 時是 `None`
    pub fn of(path: &str) -> Option<Self> {
        let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
        Some(match name.as_str() {
            "package-lock.json" | "npm-shrinkwrap.json" => Kind::PackageLock,
            "yarn.lock" => Kind::Yarn,
            "pnpm-lock.yaml" => Kind::Pnpm,
            "bun.lock" => Kind::Bun,
            "cargo.lock" => Kind::Cargo,
            "uv.lock" => Kind::Uv,
            "poetry.lock" => Kind::Poetry,
            "pdm.lock" => Kind::Pdm,
            "pipfile.lock" => Kind::Pipfile,
            "packages.lock.json" => Kind::NugetLock,
            "directory.packages.props" | "packages.config" => Kind::NugetXml,
            n if [".csproj", ".fsproj", ".vbproj"].iter().any(|s| n.ends_with(s)) => Kind::NugetXml,
            n if n.starts_with("requirements") && n.ends_with(".txt") => Kind::Requirements,
            _ => return None,
        })
    }

    pub fn eco(self) -> Eco {
        match self {
            Kind::PackageLock | Kind::Yarn | Kind::Pnpm | Kind::Bun => Eco::Npm,
            Kind::Cargo => Eco::Cargo,
            Kind::Uv | Kind::Poetry | Kind::Pdm | Kind::Pipfile | Kind::Requirements => Eco::Pypi,
            Kind::NugetLock | Kind::NugetXml => Eco::Nuget,
        }
    }

    /// 交給 OSV-Scanner 時的檔名 (它依檔名選 parser)
    pub fn scanner_name(self) -> &'static str {
        match self {
            Kind::PackageLock => "package-lock.json",
            Kind::Yarn => "yarn.lock",
            Kind::Pnpm => "pnpm-lock.yaml",
            Kind::Bun => "bun.lock",
            Kind::Cargo => "Cargo.lock",
            Kind::Uv => "uv.lock",
            Kind::Poetry => "poetry.lock",
            Kind::Pdm => "pdm.lock",
            Kind::Pipfile => "Pipfile.lock",
            Kind::Requirements => "requirements.txt",
            Kind::NugetLock | Kind::NugetXml => "packages.lock.json",
        }
    }
}

/// 一個套件版本在 lockfile 裡的紀錄
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub version: String,
    /// `version` 是最低版本：registry 沒有這一版時，安裝下一個 (NuGet 的專案檔)
    pub minimum: bool,
    /// 下載來源 (registry 或檔案的網址、git)；檔案沒寫時是 `None`
    pub source: Option<String>,
    pub hashes: BTreeSet<String>,
    pub license: Option<String>,
    pub script: bool,
    pub dev: bool,
    pub deps: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Lock {
    pub entries: Vec<Entry>,
    pub direct: BTreeSet<String>,
    /// 檔案另外指定的 registry (`--index-url`、`Pipfile.lock` 的 `sources`)
    pub registries: BTreeSet<String>,
    /// repo 自己的套件 (名稱, 版本)：OSV-Scanner 列出來時也不檢查，名稱不送出去
    pub local: BTreeSet<(String, String)>,
    /// 沒有固定版本 (`name>=1`、`-r other.txt`) 或看不懂的相依：查不了，要說出來
    pub unresolved: BTreeSet<String>,
}

impl Lock {
    /// 每個套件由哪一個直接相依帶進來 (最短路徑)；直接相依本身不列。以名稱比對，不分版本
    pub fn via(&self) -> HashMap<&str, &str> {
        let mut deps: HashMap<&str, Vec<&str>> = HashMap::new();
        for e in &self.entries {
            deps.entry(&e.name)
                .or_default()
                .extend(e.deps.iter().map(String::as_str));
        }
        let mut via = HashMap::new();
        let mut queue: VecDeque<(&str, &str)> = self.direct.iter().map(|d| (d.as_str(), d.as_str())).collect();
        while let Some((name, root)) = queue.pop_front() {
            for &dep in deps.get(name).into_iter().flatten() {
                if !self.direct.contains(dep) && !via.contains_key(dep) {
                    via.insert(dep, root);
                    queue.push_back((dep, root));
                }
            }
        }
        via
    }
}

fn text(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

fn keys(v: &Value) -> impl Iterator<Item = String> + '_ {
    v.as_object().into_iter().flat_map(|m| m.keys().cloned())
}

pub fn parse(kind: Kind, raw: &str) -> Result<Lock, String> {
    let json = || serde_json::from_str::<Value>(raw).map_err(|_| "not valid JSON".to_string());
    let toml = || raw.parse::<toml::Table>().map_err(|_| "not valid TOML".to_string());
    if !recognized(kind, raw) {
        return Err("not in the expected format".into());
    }
    Ok(match kind {
        Kind::PackageLock => package_lock(&json()?),
        Kind::Yarn => yarn(raw),
        Kind::Pnpm => pnpm(raw),
        // 套件清單由 OSV-Scanner 提供；來源與雜湊值不比對
        Kind::Bun => Lock::default(),
        Kind::Cargo | Kind::Uv | Kind::Poetry | Kind::Pdm => toml_lock(kind, &toml()?),
        Kind::Pipfile => pipfile(&json()?),
        Kind::Requirements => requirements(raw),
        Kind::NugetLock => nuget_lock(&json()?),
        Kind::NugetXml => nuget_xml(raw),
    })
}

/// 工具產生的 lockfile 一定有的標記。沒有標記的內容讀出來是「沒有套件」，不能當成檢查過
fn recognized(kind: Kind, raw: &str) -> bool {
    let line = |start: &str| raw.lines().any(|l| l.starts_with(start));
    match kind {
        Kind::PackageLock | Kind::Bun => raw.contains("\"lockfileVersion\""),
        Kind::Yarn => line("# yarn lockfile v") || line("__metadata:"),
        Kind::Pnpm => line("lockfileVersion:"),
        Kind::Cargo | Kind::Uv | Kind::Poetry | Kind::Pdm => line("[[package]]") || line("[metadata"),
        Kind::Pipfile => raw.contains("\"_meta\""),
        Kind::NugetLock => raw.contains("\"dependencies\""),
        // 手寫的檔案，可以是空的
        Kind::Requirements | Kind::NugetXml => true,
    }
}

/// npm 的 `integrity` 可以有多個，以空白分隔
fn sri(v: Option<&str>) -> BTreeSet<String> {
    v.unwrap_or_default().split_whitespace().map(str::to_string).collect()
}

const NPM_DEPS: [&str; 4] = [
    "dependencies",
    "devDependencies",
    "optionalDependencies",
    "peerDependencies",
];

fn package_lock(doc: &Value) -> Lock {
    let mut lock = Lock::default();
    let entry = |name: String, v: &Value| Entry {
        name,
        version: v["version"].as_str().unwrap_or_default().to_string(),
        source: text(&v["resolved"]),
        hashes: sri(v["integrity"].as_str()),
        license: text(&v["license"]),
        script: v["hasInstallScript"] == true,
        dev: v["dev"] == true,
        deps: ["dependencies", "optionalDependencies"]
            .iter()
            .flat_map(|k| keys(&v[*k]))
            .collect(),
        ..Entry::default()
    };
    if let Some(packages) = doc["packages"].as_object() {
        for (path, v) in packages {
            let Some((_, name)) = path.rsplit_once("node_modules/") else {
                // 根目錄與 workspace 自己的相依
                lock.direct.extend(NPM_DEPS.iter().flat_map(|k| keys(&v[*k])));
                let own = |k: &str| v[k].as_str().unwrap_or_default().to_string();
                lock.local.insert((own("name"), own("version")));
                continue;
            };
            if v["link"] == true {
                lock.local.insert((name.to_string(), String::new()));
            } else {
                // 以別名安裝時另有真正的名稱
                lock.entries
                    .push(entry(text(&v["name"]).unwrap_or_else(|| name.to_string()), v));
            }
        }
        return lock;
    }
    // lockfileVersion 1：巢狀的 dependencies
    let mut stack = vec![&doc["dependencies"]];
    while let Some(deps) = stack.pop() {
        for (name, v) in deps.as_object().into_iter().flatten() {
            let mut e = entry(name.clone(), v);
            e.deps = keys(&v["requires"]).collect();
            // 別名：`npm:<名稱>@<版本>`；git、file 的來源寫在 version
            if let Some((real, version)) = e.version.strip_prefix("npm:").and_then(|s| s.rsplit_once('@')) {
                (e.name, e.version) = (real.to_string(), version.to_string());
            } else if e.version.contains(':') {
                e.source = Some(e.version.clone());
            }
            lock.entries.push(e);
            stack.push(&v["dependencies"]);
        }
    }
    lock
}

fn unquote(s: &str) -> &str {
    let s = s.trim();
    s.strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .or_else(|| s.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')))
        .unwrap_or(s)
}

/// `name@range`、`@scope/name@range`：最前面的 `@` 是 scope
fn split_spec(spec: &str) -> Option<(&str, &str)> {
    let at = spec.get(1..)?.find('@')? + 1;
    Some((&spec[..at], &spec[at + 1..]))
}

/// yarn v1 與 berry
fn yarn(raw: &str) -> Lock {
    let mut lock = Lock::default();
    let mut current: Option<Entry> = None;
    let mut in_deps = false;
    for line in raw.lines() {
        let body = line.trim();
        if body.is_empty() || body.starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if indent == 0 {
            lock.entries.extend(current.take());
            let spec = body.trim_end_matches(':').split(',').next().unwrap_or_default();
            current = split_spec(unquote(spec.trim().trim_matches('"'))).map(|(name, range)| {
                // 別名 `foo@npm:bar@1`；berry 的一般套件是 `foo@npm:^1`
                let real = range.strip_prefix("npm:").and_then(split_spec).map_or(name, |(n, _)| n);
                // 本機的套件沒有 `resolved`
                let local = ["link:", "file:", "portal:", "workspace:"];
                Entry {
                    name: real.to_string(),
                    source: local.iter().any(|p| range.starts_with(p)).then(|| range.to_string()),
                    ..Entry::default()
                }
            });
            if current.is_none() && !body.starts_with("__metadata") {
                lock.unresolved.insert(body.to_string());
            }
            in_deps = false;
            continue;
        }
        let Some(e) = current.as_mut() else { continue };
        if indent <= 2 {
            in_deps = matches!(body, "dependencies:" | "optionalDependencies:");
            let (field, value) = body.split_once([' ', ':']).unwrap_or((body, ""));
            let value = unquote(value.trim_start_matches(':'));
            match field {
                "version" => e.version = value.to_string(),
                "resolved" => e.source = Some(value.split('#').next().unwrap_or(value).to_string()),
                "integrity" => e.hashes = sri(Some(value)),
                // `<快取版本>/<hex>`：快取版本不同時，同一個套件的值也不同，不能拿來比
                "checksum" => {
                    let (cache, hex) = value.split_once('/').unwrap_or(("", value));
                    e.hashes = BTreeSet::from([format!("berry{cache}:{hex}")]);
                }
                "resolution" => {
                    if let Some((name, from)) = split_spec(value) {
                        e.name = name.to_string();
                        // `workspace:` 是 repo 自己的套件；`npm:` 是 registry；其他是 git 或網址
                        if from.starts_with("workspace:") {
                            lock.local.insert((name.to_string(), e.version.clone()));
                            current = None;
                        } else if !from.starts_with("npm:") {
                            e.source = Some(from.to_string());
                        }
                    }
                }
                _ => {}
            }
        } else if in_deps {
            let name = body.split_once([' ', ':']).map_or(body, |(n, _)| n);
            e.deps.push(unquote(name).to_string());
        }
    }
    lock.entries.extend(current);
    // `link:`、`workspace:` 是 repo 自己的目錄
    let own = |e: &Entry| {
        e.source
            .as_deref()
            .is_some_and(|s| s.starts_with("link:") || s.starts_with("workspace:"))
    };
    let (local, entries) = lock.entries.into_iter().partition(own);
    lock.entries = entries;
    let local: Vec<Entry> = local;
    lock.local.extend(local.into_iter().map(|e| (e.name, e.version)));
    lock
}

/// pnpm：只掃 `packages:` 一節的固定格式，不解析一般的 YAML
fn pnpm(raw: &str) -> Lock {
    let mut lock = Lock::default();
    // pnpm 7 以前：`/name/1.0.0_react@18.0.0`，之後是 `name@1.0.0(react@18.0.0)`
    let old = raw
        .lines()
        .find_map(|l| l.strip_prefix("lockfileVersion:"))
        .is_some_and(|v| unquote(v.trim()).starts_with("5"));
    let mut in_packages = false;
    for line in raw.lines() {
        let body = line.trim();
        let indent = line.len() - line.trim_start().len();
        if body.is_empty() || body.starts_with('#') {
            continue;
        }
        if indent == 0 {
            in_packages = body == "packages:";
        } else if in_packages && indent == 2 && body.ends_with(':') {
            let key = unquote(body.trim_end_matches(':'));
            let spec = key.trim_start_matches('/');
            // peer 相依寫在括號內 `name@1.0.0(react@18)`
            let spec = spec.split('(').next().unwrap_or(spec);
            let parts = if old && key.starts_with('/') {
                // 名稱可以有 `_`：先找版本的開頭
                let at = if spec.starts_with('@') { 2 } else { 1 };
                let cut = spec.match_indices('/').nth(at - 1).map(|(i, _)| i);
                cut.map(|i| (&spec[..i], spec[i + 1..].split('_').next().unwrap_or_default()))
            } else if old {
                // git 與網址：`github.com/a/b/<commit>`
                Some((spec, spec))
            } else {
                split_spec(spec)
            };
            if let Some((name, version)) = parts {
                let mut e = Entry {
                    name: name.to_string(),
                    version: version.to_string(),
                    ..Entry::default()
                };
                if version.contains(':') || version.contains('/') {
                    e.source = Some(version.to_string());
                }
                lock.entries.push(e);
            } else {
                lock.unresolved.insert(key.to_string());
            }
        } else if in_packages && indent > 2 {
            let Some(e) = lock.entries.last_mut() else { continue };
            // `resolution: {integrity: sha512-…, tarball: https://…}`，或拆成多行
            for part in body
                .trim_start_matches("resolution:")
                .trim()
                .trim_matches(['{', '}'])
                .split(", ")
            {
                match part.split_once(": ").map(|(k, v)| (k.trim(), unquote(v))) {
                    Some(("integrity", v)) => e.hashes = sri(Some(v)),
                    Some(("tarball" | "repo", v)) => e.source = Some(v.to_string()),
                    Some(("requiresBuild", "true")) => e.script = true,
                    _ => {}
                }
            }
        }
    }
    lock
}

fn toml_lock(kind: Kind, doc: &toml::Table) -> Lock {
    let mut lock = Lock::default();
    let str_of = |v: Option<&toml::Value>| v.and_then(|v| v.as_str()).map(str::to_string);
    let mut needed = BTreeSet::new();
    let mut direct = Vec::new();
    for p in doc.get("package").and_then(|v| v.as_array()).into_iter().flatten() {
        let Some(name) = str_of(p.get("name")) else { continue };
        // 從 git、目錄安裝的可以沒有版本
        let version = str_of(p.get("version")).unwrap_or_default();
        let mut e = Entry {
            name,
            version,
            ..Entry::default()
        };
        let source = p.get("source");
        e.source = match kind {
            Kind::Cargo => str_of(source),
            Kind::Pdm => ["git", "url", "path"].iter().find_map(|k| str_of(p.get(*k))),
            _ => source.and_then(|s| {
                ["registry", "git", "url", "path"]
                    .iter()
                    .find_map(|k| str_of(s.get(*k)))
            }),
        };
        for list in ["wheels", "files"] {
            for f in p.get(list).and_then(|v| v.as_array()).into_iter().flatten() {
                e.hashes.extend(str_of(f.get("hash")));
            }
        }
        e.hashes.extend(p.get("sdist").and_then(|s| str_of(s.get("hash"))));
        e.hashes.extend(str_of(p.get("checksum")));
        e.deps = match p.get("dependencies") {
            Some(toml::Value::Array(list)) => list
                .iter()
                .filter_map(|d| str_of(Some(d)).or_else(|| str_of(d.get("name"))))
                // Cargo 是 `name version`，pdm 是 `name>=1`
                .filter_map(|d| {
                    let end = d
                        .find(|c: char| !(c.is_ascii_alphanumeric() || "-_.".contains(c)))
                        .unwrap_or(d.len());
                    (end > 0).then(|| d[..end].to_string())
                })
                .collect(),
            Some(toml::Value::Table(t)) => t.keys().cloned().collect(),
            _ => Vec::new(),
        };
        // repo 自己的套件：不檢查，它的相依就是直接相依
        let is_local = match kind {
            Kind::Cargo => source.is_none(),
            Kind::Uv => {
                source.is_some_and(|s| ["virtual", "editable", "directory"].iter().any(|k| s.get(*k).is_some()))
            }
            _ => false,
        };
        if is_local {
            lock.local.insert((e.name, e.version));
            direct.extend(e.deps);
        } else {
            needed.extend(e.deps.iter().map(|d| kind.eco().key(d)));
            lock.entries.push(e);
        }
    }
    lock.direct = match kind {
        Kind::Cargo | Kind::Uv => direct.into_iter().collect(),
        // poetry、pdm 的 lockfile 不寫直接相依：沒有被其他套件需要的當成直接相依
        _ => lock
            .entries
            .iter()
            .map(|e| e.name.clone())
            .filter(|n| !needed.contains(&kind.eco().key(n)))
            .collect(),
    };
    lock
}

fn pipfile(doc: &Value) -> Lock {
    let mut lock = Lock::default();
    for s in doc["_meta"]["sources"].as_array().into_iter().flatten() {
        lock.registries.extend(text(&s["url"]));
    }
    for (section, dev) in [("default", false), ("develop", true)] {
        for (name, v) in doc[section].as_object().into_iter().flatten() {
            let version = v["version"].as_str().unwrap_or_default().trim_start_matches('=');
            let source = text(&v["git"]).or_else(|| text(&v["file"]));
            lock.entries.push(Entry {
                name: name.clone(),
                version: version.to_string(),
                source,
                hashes: v["hashes"].as_array().into_iter().flatten().filter_map(text).collect(),
                dev,
                ..Entry::default()
            });
        }
    }
    lock
}

fn requirements(raw: &str) -> Lock {
    let mut lock = Lock::default();
    for line in raw.replace("\\\n", " ").lines() {
        let line = line.split(" #").next().unwrap_or_default().trim();
        if line.starts_with('#') {
            continue;
        }
        // 另一個目錄或沒寫 scheme 的 registry
        for flag in ["--index-url", "--extra-index-url", "--find-links", "-i", "-f"] {
            if let Some(rest) = line
                .strip_prefix(flag)
                .filter(|r| r.starts_with([' ', '=', '\t']) && !r.contains("://"))
            {
                lock.registries
                    .insert(rest.trim_start_matches(['=', ' ', '\t']).to_string());
            }
        }
        // 任何網址都是下載來源：`--index-url=https://…`、`name @ https://…`、`-e git+https://…`、`-r https://…`
        for word in line.split_whitespace() {
            if let Some(at) = word.find("://") {
                let scheme = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
                let start = word[..at].trim_end_matches(scheme).len();
                lock.registries
                    .insert(word[start..].trim_matches(['"', '\'', ';', ',']).to_string());
            }
        }
        // `-r`、`-c` 指到的檔案：名稱認得的，改到時會自己檢查
        for flag in ["-r", "-c", "--requirement", "--constraint"] {
            let target = line.strip_prefix(flag).map(|t| t.trim_start_matches(['=', ' ', '\t']));
            if target.is_some_and(|t| !t.contains("://") && Kind::of(t).is_none()) {
                lock.unresolved.insert(line.to_string());
            }
        }
        let editable = line.starts_with("-e") || line.starts_with("--editable");
        if line.is_empty() || line.contains("://") || (line.starts_with('-') && !editable) {
            continue;
        }
        // `name==1.0 ; python_version == "3.12" --hash=sha256:…`
        let spec = line.split(';').next().unwrap_or(line);
        let Some((name, _)) = spec.split_once("==").filter(|_| !editable) else {
            // 只留名稱：`name[extra]>=1,<2`
            let end = spec
                .find(['<', '>', '=', '!', '~', '[', ' '])
                .filter(|_| !editable)
                .unwrap_or(spec.len());
            lock.unresolved.insert(spec[..end].trim().to_string());
            continue;
        };
        let rest = &line[name.len() + 2..];
        let version = rest
            .trim_start_matches('=')
            .split([' ', ';', ','])
            .next()
            .unwrap_or_default();
        lock.entries.push(Entry {
            name: name.split('[').next().unwrap_or(name).trim().to_string(),
            version: version.to_string(),
            hashes: rest
                .split_whitespace()
                .filter_map(|w| w.strip_prefix("--hash="))
                .map(str::to_string)
                .collect(),
            ..Entry::default()
        });
    }
    lock
}

/// 交給 OSV-Scanner 的 requirements：只留套件，不讓它依 `-r`、`-c` 讀別的檔案
pub fn plain_requirements(raw: &str) -> String {
    raw.replace("\\\n", " ")
        .lines()
        .filter(|l| !l.trim_start().starts_with('-'))
        .fold(String::new(), |mut out, l| {
            out.push_str(l);
            out.push('\n');
            out
        })
}

fn nuget_lock(doc: &Value) -> Lock {
    let mut lock = Lock::default();
    for (_, packages) in doc["dependencies"].as_object().into_iter().flatten() {
        for (name, v) in packages.as_object().into_iter().flatten() {
            let kind = v["type"].as_str().unwrap_or_default();
            if kind.eq_ignore_ascii_case("Project") {
                lock.direct.extend(keys(&v["dependencies"]));
                continue;
            }
            if kind.eq_ignore_ascii_case("Direct") {
                lock.direct.insert(name.clone());
            }
            lock.entries.push(Entry {
                name: name.clone(),
                version: v["resolved"].as_str().unwrap_or_default().to_string(),
                hashes: text(&v["contentHash"]).into_iter().collect(),
                deps: keys(&v["dependencies"]).collect(),
                ..Entry::default()
            });
        }
    }
    lock
}

/// 標籤的屬性值 (不分大小寫)。只讀得懂 `Name="value"`，不解析 XML 的其他部分
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    while let Some(eq) = rest.find('=') {
        let key = rest[..eq]
            .trim_end()
            .rsplit(char::is_whitespace)
            .next()
            .unwrap_or_default();
        let value = rest[eq + 1..].trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let end = value[1..].find(quote)? + 1;
        if key.eq_ignore_ascii_case(name) {
            return Some(value[1..end].trim());
        }
        rest = &value[end + 1..];
    }
    None
}

fn nuget_xml(raw: &str) -> Lock {
    let mut lock = Lock::default();
    let mut rest = raw;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        if rest.starts_with("<!--") {
            let Some(end) = rest.find("-->") else { break };
            rest = &rest[end + 3..];
            continue;
        }
        let Some(end) = rest.find('>') else { break };
        let (tag, after) = (&rest[1..end], &rest[end + 1..]);
        let element = tag.split([' ', '\t', '\r', '\n', '/']).next().unwrap_or_default();
        let wanted = [
            "PackageReference",
            "PackageVersion",
            "GlobalPackageReference",
            "package",
        ];
        if wanted.iter().any(|w| element.eq_ignore_ascii_case(w)) {
            let name = attr(tag, "Include")
                .or_else(|| attr(tag, "Update"))
                .or_else(|| attr(tag, "id"));
            // `<PackageReference Include="X"><Version>1.0</Version></PackageReference>`
            let nested = (!tag.ends_with('/')).then(|| {
                let body = after.split("</PackageReference").next().unwrap_or_default();
                body.split_once("<Version>")
                    .and_then(|(_, v)| v.split_once("</Version>"))
                    .map(|(v, _)| v.trim())
            });
            let version = attr(tag, "Version")
                .or_else(|| attr(tag, "VersionOverride"))
                .or(nested.flatten());
            // 版本寫在別的檔案 (`Directory.Packages.props`)，或沒有固定
            if let (Some(name), None) = (name, version) {
                lock.unresolved.insert(name.to_string());
            }
            if let (Some(name), Some(version)) = (name, version) {
                let minimum = !version.starts_with('[') && !element.eq_ignore_ascii_case("package");
                let version = version.trim_start_matches('[').trim_end_matches(']');
                // 範圍、`*` 與 MSBuild 變數沒有固定的版本
                let exact = version.starts_with(|c: char| c.is_ascii_digit())
                    && version.chars().all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c));
                if exact {
                    lock.direct.insert(name.to_string());
                    lock.entries.push(Entry {
                        name: name.into(),
                        version: version.into(),
                        minimum,
                        ..Entry::default()
                    });
                } else {
                    lock.unresolved.insert(name.to_string());
                }
            }
        }
        rest = after;
    }
    lock
}

/// 沒有 lockfile 的 .NET 專案：把直接相依寫成 OSV-Scanner 讀得懂的 `packages.lock.json`
pub fn as_nuget_lock(lock: &Lock) -> String {
    // 同一個套件可能有兩個版本：每個版本放一個 framework
    let mut frameworks: Vec<BTreeMap<&str, Value>> = Vec::new();
    for e in &lock.entries {
        let v = serde_json::json!({ "type": "Direct", "resolved": e.version });
        match frameworks.iter_mut().find(|f| !f.contains_key(e.name.as_str())) {
            Some(f) => {
                f.insert(&e.name, v);
            }
            None => frameworks.push(BTreeMap::from([(e.name.as_str(), v)])),
        }
    }
    let deps: BTreeMap<String, _> = frameworks
        .into_iter()
        .enumerate()
        .map(|(i, f)| (format!("net{i}"), f))
        .collect();
    serde_json::json!({ "version": 1, "dependencies": deps }).to_string()
}

/// `package.json` 與 `package-lock.json` 的直接相依不同的名稱
pub fn manifest_mismatch(manifest: &str, lock: &str) -> Result<Vec<String>, String> {
    let parse = |s: &str| serde_json::from_str::<Value>(s).map_err(|_| "not valid JSON".to_string());
    let (manifest, lock) = (parse(manifest)?, parse(lock)?);
    let root = &lock["packages"][""];
    if !root.is_object() {
        return Ok(Vec::new()); // lockfileVersion 1 沒有記錄
    }
    let mut out = BTreeSet::new();
    for section in &NPM_DEPS[..3] {
        let (a, b) = (&manifest[*section], &root[*section]);
        out.extend(keys(a).chain(keys(b)).filter(|k| a[k] != b[k]));
    }
    // npm 把同時列在 optionalDependencies 的套件只寫一次
    out.retain(|k| {
        manifest["optionalDependencies"][k].is_null()
            || manifest["optionalDependencies"][k] != root["optionalDependencies"][k]
    });
    Ok(out.into_iter().collect())
}

/// 下載來源的判斷
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// 檔案沒寫 (NuGet、pnpm 等)
    Unstated,
    Official,
    /// uran 的 Portia：分不出是公開還是私有
    Portia,
    /// 使用者設定的私有 registry
    Private,
    /// 其他：值是給人看的來源
    Other(String),
    /// 官方網址，但指到別的套件或版本
    WrongPackage(String),
}

fn official(eco: Eco, url: &Url) -> bool {
    let hosts: &[&str] = match eco {
        Eco::Npm => &["registry.npmjs.org", "registry.yarnpkg.com"],
        Eco::Pypi => &["pypi.org", "files.pythonhosted.org"],
        Eco::Nuget => &["api.nuget.org"],
        Eco::Cargo => &["index.crates.io", "static.crates.io"],
    };
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|h| hosts.contains(&h))
}

/// `base` 是完整的 origin，或路徑的前綴 (以 `/` 為界)
fn under(url: &Url, base: &str) -> bool {
    let Ok(base) = Url::parse(base) else { return false };
    let prefix = base.path().trim_end_matches('/');
    url.origin() == base.origin()
        && url.username().is_empty()
        && url
            .path()
            .strip_prefix(prefix)
            .is_some_and(|r| r.is_empty() || r.starts_with('/'))
}

/// 官方 npm 的檔案路徑必須是這個套件的這個版本
fn npm_path_matches(path: &str, name: &str, version: &str) -> bool {
    let path = path.replace("%2f", "/").replace("%2F", "/").replace("%40", "@");
    let base = name.rsplit('/').next().unwrap_or(name);
    path == format!("/{name}/-/{base}-{version}.tgz") || path == format!("/{name}/-/{name}-{version}.tgz")
}

pub fn origin(eco: Eco, e: &Entry, portia: &[String], private: &[String]) -> Origin {
    let Some(raw) = e.source.as_deref() else {
        return Origin::Unstated;
    };
    let cargo_index = [
        "registry+https://github.com/rust-lang/crates.io-index",
        "sparse+https://index.crates.io/",
    ];
    if eco == Eco::Cargo && cargo_index.contains(&raw) {
        return Origin::Official;
    }
    let raw = raw.trim_start_matches("registry+").trim_start_matches("sparse+");
    let Ok(url) = Url::parse(raw) else {
        return Origin::Other(raw.to_string());
    };
    if private.iter().any(|b| under(&url, b)) {
        Origin::Private
    } else if portia.iter().any(|b| under(&url, b)) {
        Origin::Portia
    } else if !official(eco, &url) {
        // 帳號密碼與查詢字串不顯示
        Origin::Other(match url.host_str() {
            Some(h) => format!(
                "{}://{h}{}",
                url.scheme(),
                url.port().map(|p| format!(":{p}")).unwrap_or_default()
            ),
            None => url.scheme().to_string(),
        })
    } else if eco == Eco::Npm && !npm_path_matches(url.path(), &e.name, &e.version) {
        Origin::WrongPackage(format!("https://{}{}", url.host_str().unwrap_or_default(), url.path()))
    } else {
        Origin::Official
    }
}

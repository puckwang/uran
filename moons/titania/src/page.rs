//! 前端靜態檔 (Vite 產物)：啟動時讀進記憶體，之後不再碰檔案系統。
//!
//! - 只提供 `index.html`、[`ROOT_FILES`]、`assets/` 第一層的一般檔案；以完整路徑查表，不做任何路徑解析
//!   (`/assets/../index.html`、`%2e%2e` 都只是查不到的 key)
//! - `index.html` 在啟動時拆成範本：每個 `<script>`、`<style>`、`<link rel="stylesheet">`、
//!   `<link rel="modulepreload">` 都插入 `nonce` (每次回應換新) 與 SRI (`integrity="sha384-…"`，啟動時計算)
//! - 範本引用不存在或外部的檔案、或已帶 `nonce` / `integrity` 時拒絕啟動 (fail closed)

use std::collections::HashMap;
use std::path::Path;

use sha2::{Digest, Sha256, Sha384};

use crate::base64;

/// 單一檔案上限與總量上限 (Vite 產物遠小於此)
const MAX_FILE: u64 = 16 * 1024 * 1024;
const MAX_TOTAL: u64 = 64 * 1024 * 1024;

/// 根目錄提供的固定檔案 (圖示與 PWA 的 manifest；路由同樣以這份清單判斷)
pub const ROOT_FILES: [&str; 4] = ["uran-logo.svg", "manifest.webmanifest", "icon-192.png", "icon-512.png"];

/// `index.html` 中換成 [`Site::build_id`] 的字樣 (`<meta name="uran-build">`)
const BUILD_MARK: &str = "__URAN_BUILD__";

pub struct Asset {
    pub body: Vec<u8>,
    pub content_type: &'static str,
}

pub struct Site {
    /// 範本片段；片段之間插入 nonce
    index: Vec<String>,
    /// `/assets/<name>`、[`ROOT_FILES`]
    files: HashMap<String, Asset>,
    /// Artifact 專用網域的 `/lib/` (`dist/artifact/`)：相對路徑 → 檔案
    artifact: HashMap<String, Asset>,
    /// 前端內容的識別 (見 [`build_id`])
    build: String,
}

/// 前端內容的識別：`index.html` 與所有檔案 (路徑、內容) 的 SHA-256 前 16 個小寫 hex。
/// 內容相同就相同，與 uran 的版本無關；每段先寫長度，檔案的邊界移動也會不同。
fn build_id(index: &str, files: &[(String, Vec<u8>)]) -> String {
    let mut sorted: Vec<(&str, &[u8])> = files.iter().map(|(p, b)| (p.as_str(), b.as_slice())).collect();
    sorted.sort_unstable();
    let mut h = Sha256::new();
    for part in std::iter::once(index.as_bytes()).chain(sorted.iter().flat_map(|(p, b)| [p.as_bytes(), *b])) {
        h.update((part.len() as u64).to_be_bytes());
        h.update(part);
    }
    h.finalize()[..8].iter().map(|b| format!("{b:02x}")).collect()
}

pub fn content_type(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// `assets/` 內允許的檔名 (不含 `/`、不以 `.` 開頭)
fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
}

fn read_regular(path: &Path, total: &mut u64) -> Result<Vec<u8>, String> {
    // symlink_metadata：不跟隨符號連結 (image 內不該有；有就拒絕)
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.file_type().is_file() {
        return Err(format!("{}: not a regular file", path.display()));
    }
    if meta.len() > MAX_FILE {
        return Err(format!("{}: too large", path.display()));
    }
    *total += meta.len();
    if *total > MAX_TOTAL {
        return Err("web files are too large in total".into());
    }
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// `dist/artifact/` 的 `.js`、`.mjs` (uran 的 script 與 Mermaid)；沒有這個目錄時為空
fn artifact_files(dir: &Path, prefix: &str, total: &mut u64, out: &mut HashMap<String, Asset>) -> Result<(), String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let rel = format!("{prefix}{name}");
        if !safe_name(&name.replacen('@', "_", 1)) || rel.len() > 200 {
            continue;
        }
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            artifact_files(&entry.path(), &format!("{rel}/"), total, out)?;
        } else if name.ends_with(".js") || name.ends_with(".mjs") {
            let body = read_regular(&entry.path(), total)?;
            out.insert(
                rel,
                Asset {
                    body,
                    content_type: content_type(&name),
                },
            );
        }
    }
    Ok(())
}

impl Site {
    /// 讀取 `dir` (image 內的 `/web`)
    pub fn load(dir: &Path) -> Result<Site, String> {
        let mut total = 0;
        let index = read_regular(&dir.join("index.html"), &mut total)?;
        let index = String::from_utf8(index).map_err(|_| "index.html is not UTF-8".to_string())?;
        let mut files = Vec::new();
        for name in ROOT_FILES {
            let path = dir.join(name);
            if std::fs::symlink_metadata(&path).is_ok() {
                files.push((format!("/{name}"), read_regular(&path, &mut total)?));
            }
        }
        let assets = dir.join("assets");
        if let Ok(entries) = std::fs::read_dir(&assets) {
            for entry in entries {
                let entry = entry.map_err(|e| format!("{}: {e}", assets.display()))?;
                let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                    continue;
                };
                let ft = entry.file_type().map_err(|e| e.to_string())?;
                // 子目錄與特殊檔名不提供 (也不讀)
                if ft.is_dir() || !safe_name(&name) {
                    continue;
                }
                files.push((format!("/assets/{name}"), read_regular(&entry.path(), &mut total)?));
            }
        }
        let mut site = Site::build(&index, files)?;
        artifact_files(&dir.join("artifact"), "", &mut total, &mut site.artifact)?;
        Ok(site)
    }

    /// Artifact 專用網域的 `/lib/<path>`：完整的路徑一致才有
    pub fn artifact_file(&self, path: &str) -> Option<&Asset> {
        self.artifact.get(path)
    }

    pub fn build(index: &str, files: Vec<(String, Vec<u8>)>) -> Result<Site, String> {
        let build = build_id(index, &files);
        let files: HashMap<String, Asset> = files
            .into_iter()
            .map(|(path, body)| {
                let content_type = content_type(&path);
                (path, Asset { body, content_type })
            })
            .collect();
        let index = template(&index.replace(BUILD_MARK, &build), &files)?;
        Ok(Site {
            index,
            files,
            artifact: HashMap::new(),
            build,
        })
    }

    /// 前端內容的識別：頁面與每個回應的 `X-Uran-Build` 都帶，前端以此發現自己是舊版
    pub fn build_id(&self) -> &str {
        &self.build
    }

    /// 以這次回應的 nonce 產生 `index.html`
    pub fn index(&self, nonce: &str) -> String {
        self.index.join(nonce)
    }

    /// 以請求路徑 (未解碼的原樣) 查表
    pub fn asset(&self, path: &str) -> Option<&Asset> {
        self.files.get(path)
    }
}

pub fn sri(body: &[u8]) -> String {
    format!("sha384-{}", base64::encode(&Sha384::digest(body)))
}

/// 一個開始標籤：名稱 (小寫) 之後的位置、屬性、`>` 之後的位置
struct Tag {
    name_end: usize,
    attrs: Vec<(String, String)>,
    end: usize,
}

/// 解析 `<name ...>` 的屬性 (`start` 指向 `<`)。引號內的 `>` 不結束標籤。
fn parse_tag(html: &str, start: usize, name_len: usize) -> Result<Tag, String> {
    let b = html.as_bytes();
    let name_end = start + 1 + name_len;
    let mut i = name_end;
    let mut attrs = Vec::new();
    loop {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        if i >= b.len() {
            return Err("index.html: unterminated tag".into());
        }
        if b[i] == b'>' {
            return Ok(Tag {
                name_end,
                attrs,
                end: i + 1,
            });
        }
        let n0 = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        let name = html[n0..i].to_ascii_lowercase();
        let mut value = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                let v0 = i + 1;
                let close = b[v0..]
                    .iter()
                    .position(|&c| c == q)
                    .ok_or("index.html: unterminated attribute")?;
                value = html[v0..v0 + close].to_string();
                i = v0 + close + 1;
            } else {
                let v0 = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                value = html[v0..i].to_string();
            }
        }
        attrs.push((name, value));
    }
}

/// 標籤名稱 (不分大小寫，之後必須是空白、`>` 或 `/`)
fn tag_at(html: &str, i: usize, name: &str) -> bool {
    let b = html.as_bytes();
    let n = name.len();
    b.len() > i + 1 + n
        && b[i] == b'<'
        && b[i + 1..i + 1 + n].eq_ignore_ascii_case(name.as_bytes())
        && (b[i + 1 + n].is_ascii_whitespace() || matches!(b[i + 1 + n], b'>' | b'/'))
}

fn find_ci(html: &str, from: usize, needle: &str) -> Option<usize> {
    html.as_bytes()[from..]
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
        .map(|p| from + p)
}

/// 本機資源的路徑 (`/assets/x.js`、`./assets/x.js`、`assets/x.js`)；外部或含查詢字串的不接受。
fn local_path(url: &str) -> Result<String, String> {
    let p = url.strip_prefix("./").unwrap_or(url);
    if p.contains(':') || p.starts_with("//") || p.contains(['?', '#', '\\']) || p.is_empty() {
        return Err(format!("index.html: only local files can be referenced ({url})"));
    }
    Ok(if p.starts_with('/') {
        p.to_string()
    } else {
        format!("/{p}")
    })
}

fn template(html: &str, files: &HashMap<String, Asset>) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut i = 0;
    let b = html.as_bytes();
    while i < b.len() {
        if b[i] != b'<' {
            // 下一個 `<` (UTF-8 的多位元組字元不含 0x3C)
            let next = b[i..].iter().position(|&c| c == b'<').map_or(b.len(), |p| i + p);
            cur.push_str(&html[i..next]);
            i = next;
            continue;
        }
        if html[i..].starts_with("<!--") {
            let end = html[i..].find("-->").ok_or("index.html: unterminated comment")? + i + 3;
            cur.push_str(&html[i..end]);
            i = end;
            continue;
        }
        let kind = ["script", "style", "link"].into_iter().find(|n| tag_at(html, i, n));
        let Some(kind) = kind else {
            cur.push('<');
            i += 1;
            continue;
        };
        let tag = parse_tag(html, i, kind.len())?;
        let attr = |n: &str| tag.attrs.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
        if attr("nonce").is_some() || attr("integrity").is_some() {
            return Err(format!("index.html: <{kind}> already has nonce or integrity"));
        }
        let src = match kind {
            "script" => attr("src"),
            "style" => None,
            _ => {
                let rel = attr("rel").unwrap_or("").to_ascii_lowercase();
                let rels: Vec<&str> = rel.split_ascii_whitespace().collect();
                if rels.contains(&"stylesheet") || rels.contains(&"modulepreload") {
                    Some(attr("href").ok_or("index.html: <link> without href")?)
                } else {
                    // icon、manifest 等：不是腳本或樣式，不需要 nonce
                    cur.push_str(&html[i..tag.end]);
                    i = tag.end;
                    continue;
                }
            }
        };
        cur.push_str(&html[i..tag.name_end]);
        cur.push_str(" nonce=\"");
        parts.push(std::mem::take(&mut cur));
        cur.push('"');
        if let Some(src) = src {
            let path = local_path(src)?;
            let asset = files
                .get(&path)
                .ok_or_else(|| format!("index.html references a missing file: {path}"))?;
            cur.push_str(&format!(" integrity=\"{}\"", sri(&asset.body)));
        }
        cur.push_str(&html[tag.name_end..tag.end]);
        i = tag.end;
        // `<script>`、`<style>` 的內容原樣保留 (不把內容裡的 `<link` 當成標籤)
        if kind != "link" {
            let close = find_ci(html, i, &format!("</{kind}")).ok_or("index.html: unterminated element")?;
            cur.push_str(&html[i..close]);
            i = close;
            let gt = html[i..].find('>').ok_or("index.html: unterminated element")? + i + 1;
            cur.push_str(&html[i..gt]);
            i = gt;
        }
    }
    parts.push(cur);
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VITE: &str = r#"<!doctype html>
<html lang="zh-Hant">
  <head>
    <meta charset="UTF-8" />
    <link rel="icon" type="image/svg+xml" href="/uran-logo.svg" />
    <title>uran</title>
    <script type="module" crossorigin src="/assets/index-AbC.js"></script>
    <link rel="modulepreload" crossorigin href="/assets/vendor-x.js">
    <link rel="stylesheet" crossorigin href="/assets/index-Def.css">
  </head>
  <body>
    <div id="root"></div>
  </body>
</html>
"#;

    fn files() -> Vec<(String, Vec<u8>)> {
        vec![
            ("/assets/index-AbC.js".into(), b"console.log(1)".to_vec()),
            ("/assets/vendor-x.js".into(), b"export{}".to_vec()),
            ("/assets/index-Def.css".into(), b"body{margin:0}".to_vec()),
            ("/uran-logo.svg".into(), b"<svg/>".to_vec()),
        ]
    }

    #[test]
    fn injects_nonce_and_sri() {
        let site = Site::build(VITE, files()).unwrap();
        let html = site.index("Tk9OQ0U=");
        let js = sri(b"console.log(1)");
        let css = sri(b"body{margin:0}");
        let vendor = sri(b"export{}");
        assert!(html.contains(&format!(
            r#"<script nonce="Tk9OQ0U=" integrity="{js}" type="module" crossorigin src="/assets/index-AbC.js"></script>"#
        )));
        assert!(html.contains(&format!(
            r#"<link nonce="Tk9OQ0U=" integrity="{vendor}" rel="modulepreload" crossorigin href="/assets/vendor-x.js">"#
        )));
        assert!(html.contains(&format!(
            r#"<link nonce="Tk9OQ0U=" integrity="{css}" rel="stylesheet" crossorigin href="/assets/index-Def.css">"#
        )));
        // icon 不需要 nonce
        assert!(html.contains(r#"<link rel="icon" type="image/svg+xml" href="/uran-logo.svg" />"#));
        assert_eq!(html.matches("nonce=").count(), 3);
        // 每次回應的 nonce 不同，其他內容相同
        let other = site.index("T1RIRVI=");
        assert_eq!(other.replace("T1RIRVI=", "Tk9OQ0U="), html);
    }

    #[test]
    fn build_id_is_exact_and_changes_with_any_content() {
        let html = r#"<meta name="uran-build" content="__URAN_BUILD__" />"#;
        let file = |p: &str, b: &str| (p.to_string(), b.as_bytes().to_vec());
        let id = |index: &str, f: Vec<(String, Vec<u8>)>| Site::build(index, f).unwrap().build_id().to_string();
        let base = id(html, vec![file("/a.js", "1"), file("/b.js", "2")]);
        // 獨立驗算：以 Python hashlib 對 (8 bytes 大端長度 + 內容) 依序計算
        assert_eq!(base, "b1976d7860f69ae7");
        // 讀取順序不影響
        assert_eq!(id(html, vec![file("/b.js", "2"), file("/a.js", "1")]), base);
        // 內容、檔名、index.html、檔案邊界改變都不同
        for other in [
            id(html, vec![file("/a.js", "1"), file("/b.js", "3")]),
            id(html, vec![file("/a.js", "1"), file("/c.js", "2")]),
            id(html, vec![file("/a.js", "1")]),
            id(html, vec![file("/a.js", "1/b.js2")]),
            id(&format!("{html} "), vec![file("/a.js", "1"), file("/b.js", "2")]),
        ] {
            assert_ne!(other, base);
        }
        let site = Site::build(html, vec![file("/a.js", "1"), file("/b.js", "2")]).unwrap();
        assert_eq!(
            site.index("n"),
            format!(r#"<meta name="uran-build" content="{base}" />"#)
        );
    }

    #[test]
    fn sri_values_are_exact() {
        // 獨立驗算：printf 'console.log(1)' | openssl dgst -sha384 -binary | base64
        assert_eq!(
            sri(b"console.log(1)"),
            "sha384-vuz+yO71bcb30P4dMUNzy6/D2y+6d/n0KcOnt5clJtTBxEDoKAqGay0stFlC8Dpr"
        );
    }

    #[test]
    fn inline_scripts_and_styles_get_a_nonce_and_their_content_is_not_parsed() {
        let html = "<html><STYLE>a{}</STYLE><script>var s='<link rel=stylesheet href=/x.css>'</script></html>";
        let site = Site::build(html, vec![]).unwrap();
        assert_eq!(
            site.index("N"),
            "<html><STYLE nonce=\"N\">a{}</STYLE><script nonce=\"N\">var s='<link rel=stylesheet href=/x.css>'</script></html>"
        );
    }

    #[test]
    fn relative_paths_resolve_to_assets() {
        let html = r#"<script type="module" src="./assets/index-AbC.js"></script><link rel=stylesheet href=assets/index-Def.css>"#;
        let site = Site::build(html, files()).unwrap();
        assert_eq!(site.index("N").matches("integrity=\"sha384-").count(), 2);
    }

    #[test]
    fn comments_are_kept_as_is() {
        let site = Site::build("<!-- <script src=/nope.js></script> --><p>x</p>", vec![]).unwrap();
        assert_eq!(site.index("N"), "<!-- <script src=/nope.js></script> --><p>x</p>");
    }

    #[test]
    fn refuses_external_missing_or_preset_attributes() {
        for bad in [
            r#"<script src="https://cdn.example.com/x.js"></script>"#,
            r#"<script src="//cdn.example.com/x.js"></script>"#,
            r#"<script src="/assets/missing.js"></script>"#,
            r#"<script src="/assets/index-AbC.js?v=1"></script>"#,
            r#"<script src="data:text/javascript,alert(1)"></script>"#,
            r#"<script nonce="fixed" src="/assets/index-AbC.js"></script>"#,
            r#"<script integrity="sha384-x" src="/assets/index-AbC.js"></script>"#,
            r#"<link rel="stylesheet" href="https://evil.example/x.css">"#,
            r#"<link rel="stylesheet">"#,
            r#"<script src="/assets/index-AbC.js">"#,
            r#"<script src="/assets/index-AbC.js"#,
            "<!-- open",
        ] {
            assert!(Site::build(bad, files()).is_err(), "{bad}");
        }
    }

    #[test]
    fn lookup_is_exact_and_never_resolves_paths() {
        let site = Site::build(VITE, files()).unwrap();
        assert!(site.asset("/assets/index-AbC.js").is_some());
        for p in [
            "/assets/../index.html",
            "/assets/%2e%2e/index.html",
            "/assets/..%2findex.html",
            "/assets//index-AbC.js",
            "/assets/./index-AbC.js",
            "/ASSETS/index-AbC.js",
            "/assets/index-AbC.js/",
            "/index.html",
            "/assets/",
        ] {
            assert!(site.asset(p).is_none(), "{p}");
        }
        assert_eq!(site.asset("/uran-logo.svg").unwrap().content_type, "image/svg+xml");
        assert_eq!(
            site.asset("/assets/index-Def.css").unwrap().content_type,
            "text/css; charset=utf-8"
        );
    }

    #[test]
    fn load_reads_only_allowed_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), VITE).unwrap();
        std::fs::write(dir.path().join("secret.txt"), "no").unwrap();
        std::fs::create_dir(dir.path().join("assets")).unwrap();
        for (p, b) in files() {
            std::fs::write(dir.path().join(p.trim_start_matches('/')), b).unwrap();
        }
        std::fs::write(dir.path().join("manifest.webmanifest"), "{}").unwrap();
        std::fs::write(dir.path().join("icon-192.PNG"), "no").unwrap();
        std::fs::write(dir.path().join("assets/.hidden"), "no").unwrap();
        std::fs::create_dir(dir.path().join("assets/sub")).unwrap();
        std::fs::write(dir.path().join("assets/sub/x.js"), "no").unwrap();
        let site = Site::load(dir.path()).unwrap();
        let mut keys: Vec<_> = site.files.keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "/assets/index-AbC.js",
                "/assets/index-Def.css",
                "/assets/vendor-x.js",
                "/manifest.webmanifest",
                "/uran-logo.svg"
            ]
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/hostname", dir.path().join("assets/link.js")).unwrap();
            assert!(Site::load(dir.path()).is_err(), "symlinks are refused");
        }
    }
}

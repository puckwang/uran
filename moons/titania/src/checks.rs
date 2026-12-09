//! 每個請求的檢查 (docs/web/README.md「請求檢查」)：比對一律是位元組完全相等，不做正規化
//! (大小寫、尾點、空白、重複 header 都不放行)。

use std::collections::HashMap;

use axum::http::{HeaderMap, Uri};
use sha2::{Digest, Sha256};
use uran_web_proto::Invalid;

/// header 只出現一次時回傳它的值；沒有或重複都是 `None` (重複 header 可能被不同元件取不同值)。
pub fn single<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a [u8]> {
    let mut it = headers.get_all(name).iter();
    let first = it.next()?;
    if it.next().is_some() {
        return None;
    }
    Some(first.as_bytes())
}

/// `X-Uran-Poll` (前端的背景輪詢，不延長 session 閒置時間)：沒有時 `Some(false)`；正好一個且位元組完全等於
/// `1` 時 `Some(true)`；其他 (重複、空白、`true`、`01` 等) 一律 `None` (400)。
/// 不把未知值當成一般請求：值不明時不猜測請求的意圖，拒絕 (fail closed)。
pub fn poll(headers: &HeaderMap) -> Option<bool> {
    if !headers.contains_key("x-uran-poll") {
        return Some(false);
    }
    match single(headers, "x-uran-poll") {
        Some(b"1") => Some(true),
        _ => None,
    }
}

/// absolute-form (`GET https://x/ HTTP/1.1`) 與 authority-form (`CONNECT`)：只接受 origin-form
pub fn origin_form(uri: &Uri) -> bool {
    uri.scheme().is_none() && uri.authority().is_none() && uri.path().starts_with('/')
}

/// Host 必須正好是 `<hostname>:<port>` (hostname 為 init 的 `web.hostname`，預設 `localhost`)
pub fn host(headers: &HeaderMap, hostname: &str, port: u16) -> bool {
    single(headers, "host") == Some(format!("{hostname}:{port}").as_bytes())
}

/// API 只接受 `same-origin`；頁面與靜態檔另可為 `none` (網址列、書籤)。沒有這個 header 一律拒絕。
pub fn sec_fetch_site(headers: &HeaderMap, api: bool) -> bool {
    match single(headers, "sec-fetch-site") {
        Some(b"same-origin") => true,
        Some(b"none") => !api,
        _ => false,
    }
}

/// 寫入類請求的 Origin 必須正好是 `https://<hostname>:<port>`
pub fn origin(headers: &HeaderMap, hostname: &str, port: u16) -> bool {
    single(headers, "origin") == Some(format!("https://{hostname}:{port}").as_bytes())
}

/// JSON API 接受的 Content-Type (位元組完全相等)：前端送 `application/json`
pub const JSON_TYPES: &[&[u8]] = &[b"application/json", b"application/json; charset=utf-8"];
/// CSP 回報 (Reporting API) 接受的 Content-Type：Chromium 送的正好是 `application/reports+json`
pub const REPORT_TYPES: &[&[u8]] = &[b"application/reports+json"];

/// Content-Type 必須是 [`JSON_TYPES`] 之一
pub fn json_content_type(headers: &HeaderMap) -> bool {
    media_type(headers, JSON_TYPES)
}

/// Content-Type 正好一個，且與 `allowed` 之一位元組完全相等；不轉小寫、不去空白、不解析參數
/// (大小寫、多空白、`charset=UTF-8`、重複參數、尾分號、重複 header 都拒絕)
pub fn media_type(headers: &HeaderMap, allowed: &[&[u8]]) -> bool {
    single(headers, "content-type").is_some_and(|v| allowed.contains(&v))
}

/// 常數時間比較 (先取 SHA-256，長度不同也不會提早結束)
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let (x, y) = (Sha256::digest(a), Sha256::digest(b));
    x.iter().zip(y.iter()).fold(0u8, |acc, (p, q)| acc | (p ^ q)) == 0
}

/// application/x-www-form-urlencoded 的值 (`+` 為空白)；非法的 `%` 或非 UTF-8 為 `None`
pub fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let hex = |c: u8| (c as char).to_digit(16);
                let hi = hex(*b.get(i + 1)?)?;
                let lo = hex(*b.get(i + 2)?)?;
                out.push((hi * 16 + lo) as u8);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// 查詢字串：只接受 `allowed` 的 key、每個 key 最多一次、全部都要有。
pub fn query(raw: Option<&str>, allowed: &[&'static str]) -> Result<HashMap<&'static str, String>, Invalid> {
    let bad = |reason| Invalid { field: "query", reason };
    let mut out = HashMap::new();
    if let Some(raw) = raw.filter(|r| !r.is_empty()) {
        for pair in raw.split('&') {
            let (k, v) = pair.split_once('=').ok_or(bad("use key=value"))?;
            let k = percent_decode(k).ok_or(bad("invalid encoding"))?;
            let key = *allowed.iter().find(|a| **a == k).ok_or(bad("unknown parameter"))?;
            let v = percent_decode(v).ok_or(bad("invalid encoding"))?;
            if out.insert(key, v).is_some() {
                return Err(bad("duplicate parameter"));
            }
        }
    }
    if out.len() != allowed.len() {
        return Err(bad("missing parameter"));
    }
    Ok(out)
}

/// 十進位正整數 (不接受 `+`、前導 0、空白)
pub fn decimal(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > 16 || s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn h(pairs: &[(&'static str, &[u8])]) -> HeaderMap {
        let mut m = HeaderMap::new();
        for (k, v) in pairs {
            m.append(*k, HeaderValue::from_bytes(v).unwrap());
        }
        m
    }

    #[test]
    fn poll_header_is_exactly_one() {
        assert_eq!(poll(&h(&[])), Some(false));
        assert_eq!(poll(&h(&[("x-other", b"1")])), Some(false));
        assert_eq!(poll(&h(&[("x-uran-poll", b"1")])), Some(true));
        // 變形一律拒絕 (不當成一般請求，也不當成輪詢)
        for bad in [
            &[("x-uran-poll", b"".as_slice())][..],
            &[("x-uran-poll", b"0")],
            &[("x-uran-poll", b"01")],
            &[("x-uran-poll", b"1 ")],
            &[("x-uran-poll", b" 1")],
            &[("x-uran-poll", b"1\t")],
            &[("x-uran-poll", b"1,1")],
            &[("x-uran-poll", b"true")],
            &[("x-uran-poll", b"TRUE")],
            &[("x-uran-poll", b"yes")],
            &[("x-uran-poll", b"%31")],
            &[("x-uran-poll", "\u{ff11}".as_bytes())],
            &[("x-uran-poll", b"\xb1")],
            &[("x-uran-poll", b"1"), ("x-uran-poll", b"1")],
            &[("x-uran-poll", b"1"), ("x-uran-poll", b"0")],
            &[("x-uran-poll", b"0"), ("x-uran-poll", b"1")],
        ] {
            assert_eq!(poll(&h(bad)), None, "{bad:?}");
        }
    }

    #[test]
    fn host_is_exact() {
        assert!(host(&h(&[("host", b"localhost:1781")]), "localhost", 1781));
        for bad in [
            &b"LOCALHOST:1781"[..],
            b"Localhost:1781",
            b"localhost.:1781",
            b"localhost:1781.",
            b"localhost",
            b"localhost:443",
            b"localhost:01781",
            b"localhost:1781 ",
            b" localhost:1781",
            b"127.0.0.1:1781",
            b"[::1]:1781",
            b"user@localhost:1781",
            b"localhost:1781@evil.example",
            b"evil.example",
            b"localhost%2e:1781",
            b"",
        ] {
            assert!(
                !host(&h(&[("host", bad)]), "localhost", 1781),
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
        assert!(!host(&HeaderMap::new(), "localhost", 1781), "missing");
        assert!(
            !host(
                &h(&[("host", b"localhost:1781"), ("host", b"localhost:1781")]),
                "localhost",
                1781
            ),
            "duplicate"
        );
        assert!(
            !host(&h(&[("host", b"localhost:1781")]), "localhost", 1782),
            "port from init"
        );
    }

    #[test]
    fn origin_form_only() {
        for ok in ["/", "/api/session", "/a?b=c"] {
            assert!(origin_form(&ok.parse().unwrap()), "{ok}");
        }
        for bad in [
            "https://localhost:1781/",
            "http://evil.example/api/session",
            "localhost:1781",
            "*",
        ] {
            assert!(!origin_form(&bad.parse().unwrap()), "{bad}");
        }
    }

    #[test]
    fn sec_fetch_site_rules() {
        let sfs = |v: &'static [u8]| h(&[("sec-fetch-site", v)]);
        assert!(sec_fetch_site(&sfs(b"same-origin"), true));
        assert!(sec_fetch_site(&sfs(b"same-origin"), false));
        assert!(sec_fetch_site(&sfs(b"none"), false));
        assert!(!sec_fetch_site(&sfs(b"none"), true), "API is never a navigation");
        for bad in [&b"cross-site"[..], b"same-site", b"Same-Origin", b"same-origin ", b""] {
            assert!(!sec_fetch_site(&sfs(bad), false), "{bad:?}");
            assert!(!sec_fetch_site(&sfs(bad), true), "{bad:?}");
        }
        assert!(!sec_fetch_site(&HeaderMap::new(), false), "missing");
        assert!(
            !sec_fetch_site(
                &h(&[("sec-fetch-site", b"same-origin"), ("sec-fetch-site", b"cross-site")]),
                true
            ),
            "duplicate"
        );
    }

    #[test]
    fn origin_is_exact() {
        assert!(origin(&h(&[("origin", b"https://localhost:1781")]), "localhost", 1781));
        for bad in [
            &b"http://localhost:1781"[..],
            b"https://localhost:1781/",
            b"https://LOCALHOST:1781",
            b"https://localhost.:1781",
            b"https://localhost",
            b"https://127.0.0.1:1781",
            b"https://localhost:1781.evil.example",
            b"null",
            b"",
        ] {
            assert!(!origin(&h(&[("origin", bad)]), "localhost", 1781), "{bad:?}");
        }
        assert!(!origin(&HeaderMap::new(), "localhost", 1781));
        assert!(!origin(
            &h(&[
                ("origin", b"https://localhost:1781"),
                ("origin", b"https://localhost:1781")
            ]),
            "localhost",
            1781
        ));
    }

    /// 自訂網域：只接受 init 的網域；localhost 與相近的名稱都拒絕
    #[test]
    fn custom_hostname_is_exact() {
        let name = "uran.home.test";
        assert!(host(&h(&[("host", b"uran.home.test:1781")]), name, 1781));
        assert!(origin(&h(&[("origin", b"https://uran.home.test:1781")]), name, 1781));
        for bad in [
            &b"localhost:1781"[..],
            b"URAN.home.test:1781",
            b"uran.home.test.:1781",
            b"x.uran.home.test:1781",
            b"home.test:1781",
            b"uran.home.test.evil:1781",
            b"uran.home.test:1781.evil",
            b"uran%2ehome.test:1781",
            b"uran.home.test",
            b"uran.home.test:443",
            b"127.0.0.1:1781",
        ] {
            assert!(
                !host(&h(&[("host", bad)]), name, 1781),
                "{:?}",
                String::from_utf8_lossy(bad)
            );
            let o = [&b"https://"[..], bad].concat();
            assert!(
                !origin(&h(&[("origin", &o)]), name, 1781),
                "{:?}",
                String::from_utf8_lossy(&o)
            );
        }
        assert!(!origin(&h(&[("origin", b"http://uran.home.test:1781")]), name, 1781));
        assert!(!host(&h(&[("host", b"localhost:1781")]), "localhost", 1782));
    }

    #[test]
    fn content_types() {
        for ok in [&b"application/json"[..], b"application/json; charset=utf-8"] {
            assert!(json_content_type(&h(&[("content-type", ok)])), "{ok:?}");
        }
        for bad in [
            // 大小寫、空白、參數的變形 (不做正規化)
            &b"Application/JSON"[..],
            b"application/JSON",
            b"application/json; charset=UTF-8",
            b"application/json;charset=utf-8",
            b"application/json;  charset=utf-8",
            b"application/json ; charset=utf-8",
            b"application/json; charset = utf-8",
            b"application/json; charset=\"utf-8\"",
            b"application/json; charset=utf-8; charset=utf-8",
            b"application/json; charset=utf-8;",
            b"application/json;",
            b"application/json ",
            b" application/json",
            b"application/json\t",
            // 其他型別
            b"text/plain",
            b"application/x-www-form-urlencoded",
            b"multipart/form-data; boundary=x",
            b"application/json; charset=latin1",
            b"application/json; charset=utf-8; x=y",
            b"application/jsonp",
            b"application/json-patch+json",
            b"application/reports+json",
            b"text/plain; application/json",
            b"",
        ] {
            assert!(!json_content_type(&h(&[("content-type", bad)])), "{bad:?}");
        }
        assert!(!json_content_type(&HeaderMap::new()));
        assert!(!json_content_type(&h(&[
            ("content-type", b"application/json"),
            ("content-type", b"text/plain")
        ])));
        assert!(!json_content_type(&h(&[
            ("content-type", b"application/json"),
            ("content-type", b"application/json")
        ])));
        // CSP 回報
        assert!(media_type(
            &h(&[("content-type", b"application/reports+json")]),
            REPORT_TYPES
        ));
        for bad in [
            &b"application/json"[..],
            b"Application/Reports+JSON",
            b"application/reports+json; charset=utf-8",
            b"application/reports+json;",
            b"application/csp-report",
        ] {
            assert!(!media_type(&h(&[("content-type", bad)]), REPORT_TYPES), "{bad:?}");
        }
    }

    #[test]
    fn constant_time_compare() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"abcd"));
        assert!(!ct_eq(b"", b"a"));
    }

    #[test]
    fn query_parsing() {
        let q = query(
            Some("source=host&days=7&q=%E9%83%A8%E7%BD%B2+x&page=1"),
            &["source", "days", "q", "page"],
        )
        .unwrap();
        assert_eq!(q["q"], "部署 x");
        assert_eq!(q["days"], "7");
        assert!(query(Some("q="), &["q"]).unwrap()["q"].is_empty());
        assert!(query(None, &[]).unwrap().is_empty());
        for bad in [
            "status=open&status=all",
            "status=open&x=1",
            "status",
            "status=%zz",
            "status=%ff",
            "stat%75s=open&status=all",
            "",
        ] {
            assert!(query(Some(bad), &["status"]).is_err(), "{bad}");
        }
        assert!(query(Some("x=1"), &[]).is_err());
    }

    #[test]
    fn decimals_are_strict() {
        assert_eq!(decimal("1"), Some(1));
        assert_eq!(decimal("9007199254740991"), Some(9007199254740991));
        for bad in [
            "",
            "0",
            "01",
            "+1",
            "-1",
            " 1",
            "1 ",
            "1.0",
            "1e3",
            "0x1",
            "１",
            "12345678901234567",
        ] {
            assert_eq!(decimal(bad), None, "{bad}");
        }
    }
}

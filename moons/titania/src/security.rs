//! 所有回應都帶的安全 header (docs/web/README.md「安全 header」)。

use axum::http::header::{HeaderMap, HeaderName, HeaderValue};

/// Permissions-Policy：一律關閉的功能；`clipboard-write` 由 [`permissions_policy`] 加上
const PERMISSIONS: &str = "accelerometer=(), ambient-light-sensor=(), attribution-reporting=(), autoplay=(), \
bluetooth=(), browsing-topics=(), camera=(), clipboard-read=(), compute-pressure=(), \
display-capture=(), encrypted-media=(), fullscreen=(), gamepad=(), geolocation=(), gyroscope=(), hid=(), \
identity-credentials-get=(), idle-detection=(), local-fonts=(), magnetometer=(), microphone=(), midi=(), \
otp-credentials=(), payment=(), picture-in-picture=(), publickey-credentials-create=(), \
publickey-credentials-get=(), screen-wake-lock=(), serial=(), speaker-selection=(), storage-access=(), usb=(), \
web-share=(), window-management=(), xr-spatial-tracking=()";

/// 除了寫入剪貼簿 (`clipboard`：允許的 origin)，其他功能都關閉
pub fn permissions_policy(clipboard: &str) -> String {
    format!("clipboard-write={clipboard}, {PERMISSIONS}")
}

pub fn csp(nonce: &str, artifacts: &str) -> String {
    format!(
        "default-src 'none'; script-src 'nonce-{nonce}' 'strict-dynamic'; style-src 'nonce-{nonce}'; \
img-src 'self' data:; font-src 'self'; connect-src 'self'; manifest-src 'self'; form-action 'self'; \
frame-src {artifacts}; frame-ancestors 'none'; base-uri 'none'; object-src 'none'; worker-src 'none'; \
require-trusted-types-for 'script'; trusted-types 'none'; report-to csp"
    )
}

/// 固定值的 header (CSP 以外)。
///
/// 不送 `Strict-Transport-Security`：HSTS 作用於整個 host `localhost` (不分 port)，會讓使用者所有
/// `http://localhost:*` 的開發伺服器被強制升級成 https 而無法使用；WebUI 本來就只提供 HTTPS。
pub const FIXED: [(&str, &str); 10] = [
    ("reporting-endpoints", "csp=\"/api/csp-report\""),
    ("cross-origin-opener-policy", "same-origin"),
    ("cross-origin-embedder-policy", "require-corp"),
    ("cross-origin-resource-policy", "same-origin"),
    ("origin-agent-cluster", "?1"),
    ("x-content-type-options", "nosniff"),
    ("x-frame-options", "DENY"),
    ("referrer-policy", "no-referrer"),
    ("cache-control", "no-store"),
    ("x-dns-prefetch-control", "off"),
];

/// 覆寫 (不是附加) 所有安全 header，並移除 `Server`。
/// `artifacts`：Artifact 專用的 origin，唯一可以嵌入、可以寫入剪貼簿的
pub fn apply(headers: &mut HeaderMap, nonce: &str, artifacts: &str) {
    // nonce 由 random::nonce 產生 (base64)，一定是合法的 header 值；萬一不是就整個拒絕顯示 (不送不安全的 CSP)
    let csp = HeaderValue::from_str(&csp(nonce, artifacts)).unwrap_or(HeaderValue::from_static("default-src 'none'"));
    headers.insert(HeaderName::from_static("content-security-policy"), csp);
    let permissions = permissions_policy(&format!("(self \"{artifacts}\")"));
    if let Ok(v) = HeaderValue::from_str(&permissions) {
        headers.insert(HeaderName::from_static("permissions-policy"), v);
    }
    for (name, value) in FIXED {
        headers.insert(HeaderName::from_static(name), HeaderValue::from_static(value));
    }
    headers.remove("server");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csp_matches_the_spec_exactly() {
        assert_eq!(
            csp("abc=", "https://a.localhost:1"),
            "default-src 'none'; script-src 'nonce-abc=' 'strict-dynamic'; style-src 'nonce-abc='; \
img-src 'self' data:; font-src 'self'; connect-src 'self'; manifest-src 'self'; form-action 'self'; \
frame-src https://a.localhost:1; frame-ancestors 'none'; base-uri 'none'; object-src 'none'; worker-src 'none'; \
require-trusted-types-for 'script'; trusted-types 'none'; report-to csp"
        );
    }

    #[test]
    fn all_headers_are_set_and_overwrite_existing_ones() {
        let mut h = HeaderMap::new();
        h.insert("server", HeaderValue::from_static("hyper"));
        h.insert("cache-control", HeaderValue::from_static("max-age=3600"));
        h.append("x-frame-options", HeaderValue::from_static("SAMEORIGIN"));
        apply(&mut h, "bm9uY2U=", "https://a.localhost:1");
        assert!(h.get("server").is_none());
        assert_eq!(h.get_all("cache-control").iter().count(), 1);
        assert_eq!(h["cache-control"], "no-store");
        assert_eq!(h.get_all("x-frame-options").iter().count(), 1);
        assert_eq!(h["x-frame-options"], "DENY");
        assert!(
            h["content-security-policy"]
                .to_str()
                .unwrap()
                .contains("'nonce-bm9uY2U='")
        );
        for (name, value) in [
            ("reporting-endpoints", "csp=\"/api/csp-report\""),
            ("cross-origin-opener-policy", "same-origin"),
            ("cross-origin-embedder-policy", "require-corp"),
            ("cross-origin-resource-policy", "same-origin"),
            ("origin-agent-cluster", "?1"),
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "no-referrer"),
            ("x-dns-prefetch-control", "off"),
        ] {
            assert_eq!(h[name], value, "{name}");
        }
        assert_eq!(h.len(), 12, "CSP, permissions + 10 fixed");
        // 不送 HSTS (會影響 localhost 的其他 port)
        assert!(h.get("strict-transport-security").is_none());
    }

    #[test]
    fn permissions_policy_only_allows_clipboard_write() {
        let mut allowed = Vec::new();
        let policy = permissions_policy("(self)");
        for item in policy.split(", ") {
            let (name, value) = item.split_once('=').unwrap();
            assert!(
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'),
                "{name}"
            );
            if value != "()" {
                allowed.push(item);
            }
        }
        assert_eq!(allowed, ["clipboard-write=(self)"]);
        assert!(policy.contains("camera=()") && policy.contains("microphone=()"));
    }
}

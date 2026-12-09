//! 所有回應都帶的安全 header (docs/web/README.md「安全 header」)。

use axum::http::header::{HeaderMap, HeaderName, HeaderValue};

/// Permissions-Policy：除 `clipboard-write=(self)` 外全部關閉
pub const PERMISSIONS_POLICY: &str = "accelerometer=(), ambient-light-sensor=(), attribution-reporting=(), autoplay=(), \
bluetooth=(), browsing-topics=(), camera=(), clipboard-read=(), clipboard-write=(self), compute-pressure=(), \
display-capture=(), encrypted-media=(), fullscreen=(), gamepad=(), geolocation=(), gyroscope=(), hid=(), \
identity-credentials-get=(), idle-detection=(), local-fonts=(), magnetometer=(), microphone=(), midi=(), \
otp-credentials=(), payment=(), picture-in-picture=(), publickey-credentials-create=(), \
publickey-credentials-get=(), screen-wake-lock=(), serial=(), speaker-selection=(), storage-access=(), usb=(), \
web-share=(), window-management=(), xr-spatial-tracking=()";

pub fn csp(nonce: &str) -> String {
    format!(
        "default-src 'none'; script-src 'nonce-{nonce}' 'strict-dynamic'; style-src 'nonce-{nonce}'; \
img-src 'self' data:; font-src 'self'; connect-src 'self'; manifest-src 'self'; form-action 'self'; \
frame-ancestors 'none'; base-uri 'none'; object-src 'none'; worker-src 'none'; \
require-trusted-types-for 'script'; trusted-types 'none'; report-to csp"
    )
}

/// 固定值的 header (CSP 以外)。
///
/// 不送 `Strict-Transport-Security`：HSTS 作用於整個 host `localhost` (不分 port)，會讓使用者所有
/// `http://localhost:*` 的開發伺服器被強制升級成 https 而無法使用；WebUI 本來就只提供 HTTPS。
pub const FIXED: [(&str, &str); 11] = [
    ("reporting-endpoints", "csp=\"/api/csp-report\""),
    ("cross-origin-opener-policy", "same-origin"),
    ("cross-origin-embedder-policy", "require-corp"),
    ("cross-origin-resource-policy", "same-origin"),
    ("origin-agent-cluster", "?1"),
    ("x-content-type-options", "nosniff"),
    ("x-frame-options", "DENY"),
    ("referrer-policy", "no-referrer"),
    ("permissions-policy", PERMISSIONS_POLICY),
    ("cache-control", "no-store"),
    ("x-dns-prefetch-control", "off"),
];

/// 覆寫 (不是附加) 所有安全 header，並移除 `Server`。
pub fn apply(headers: &mut HeaderMap, nonce: &str) {
    // nonce 由 random::nonce 產生 (base64)，一定是合法的 header 值；萬一不是就整個拒絕顯示 (不送不安全的 CSP)
    let csp = HeaderValue::from_str(&csp(nonce)).unwrap_or(HeaderValue::from_static("default-src 'none'"));
    headers.insert(HeaderName::from_static("content-security-policy"), csp);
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
            csp("abc="),
            "default-src 'none'; script-src 'nonce-abc=' 'strict-dynamic'; style-src 'nonce-abc='; \
img-src 'self' data:; font-src 'self'; connect-src 'self'; manifest-src 'self'; form-action 'self'; \
frame-ancestors 'none'; base-uri 'none'; object-src 'none'; worker-src 'none'; \
require-trusted-types-for 'script'; trusted-types 'none'; report-to csp"
        );
    }

    #[test]
    fn all_headers_are_set_and_overwrite_existing_ones() {
        let mut h = HeaderMap::new();
        h.insert("server", HeaderValue::from_static("hyper"));
        h.insert("cache-control", HeaderValue::from_static("max-age=3600"));
        h.append("x-frame-options", HeaderValue::from_static("SAMEORIGIN"));
        apply(&mut h, "bm9uY2U=");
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
        assert_eq!(h.len(), 12, "CSP + 11 fixed");
        // 不送 HSTS (會影響 localhost 的其他 port)
        assert!(h.get("strict-transport-security").is_none());
    }

    #[test]
    fn permissions_policy_only_allows_clipboard_write() {
        let mut allowed = Vec::new();
        for item in PERMISSIONS_POLICY.split(", ") {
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
        assert!(PERMISSIONS_POLICY.contains("camera=()") && PERMISSIONS_POLICY.contains("microphone=()"));
    }
}

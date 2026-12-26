//! 接不到 dev server 時的錯誤頁。內容固定，只帶入 Environment 名稱與 port。

use hyper::body::Bytes;
use hyper::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HeaderValue, X_CONTENT_TYPE_OPTIONS};
use hyper::{Response, StatusCode};

use crate::control::{OpenError, Reason, Route};

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn page(status: StatusCode, title: &str, hint: &str) -> Response<Bytes> {
    let html = format!(
        "<!doctype html><html lang=\"zh-Hant-TW\"><meta charset=\"utf-8\"><meta name=\"viewport\" \
         content=\"width=device-width\"><title>{t}</title><style>:root{{color-scheme:light dark}}body{{font:16px/1.6 \
         system-ui,sans-serif;max-width:40rem;margin:20vh auto 0;padding:0 1.5rem}}h1{{font-size:1.25rem}}</style>\
         <h1>{t}</h1><p>{h}</p></html>\n",
        t = escape(title),
        h = escape(hint)
    );
    let mut res = Response::new(Bytes::from(html));
    *res.status_mut() = status;
    let h = res.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'"),
    );
    res
}

/// Host 不是登記的名稱 (不把收到的 Host 寫進頁面)
pub fn unknown_host() -> Response<Bytes> {
    page(
        StatusCode::MISDIRECTED_REQUEST,
        "這個網址沒有轉送",
        "名稱可能打錯，或轉送已停止。到 uran 的環境頁查看目前的網址。",
    )
}

pub fn bad_request() -> Response<Bytes> {
    page(StatusCode::BAD_REQUEST, "無法處理這個請求", "只接受一般的 HTTP 請求。")
}

pub fn unavailable(r: &Route, why: &OpenError) -> Response<Bytes> {
    let (env, port) = (&r.environment, r.port);
    let (status, title, hint) = match why {
        OpenError::Failed(Reason::Refused) => (
            StatusCode::BAD_GATEWAY,
            format!("容器的 port {port} 沒有程式在聽"),
            format!("在環境 {env} 啟動 dev server，再重新整理。"),
        ),
        OpenError::Failed(Reason::Stopped) => (
            StatusCode::BAD_GATEWAY,
            format!("環境 {env} 的容器沒在執行"),
            "開始一段對話或 session，並啟動 dev server，再重新整理。".into(),
        ),
        OpenError::Failed(Reason::Other) => (
            StatusCode::BAD_GATEWAY,
            format!("容器的 port {port} 沒有回應"),
            "dev server 關閉了連線。看它的輸出，再重新整理。".into(),
        ),
        OpenError::NotConnected | OpenError::Timeout => (
            StatusCode::GATEWAY_TIMEOUT,
            "uran 暫時連不到容器".into(),
            "稍後重新整理。一直出現時，執行 uran logs daemon 查看原因。".into(),
        ),
    };
    page(status, &title, &hint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_escape_what_they_show() {
        let r = Route {
            environment: "<script>\"&".into(),
            port: 5173,
        };
        let res = unavailable(&r, &OpenError::Failed(Reason::Refused));
        assert_eq!(res.status(), 502);
        let body = String::from_utf8(res.body().to_vec()).unwrap();
        assert!(body.contains("容器的 port 5173 沒有程式在聽") && !body.contains("<script>"));
        assert!(body.contains("&lt;script&gt;&quot;&amp;"));
        assert_eq!(unknown_host().status(), 421);
    }
}

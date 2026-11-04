# 架構

Ariel 是 Uran System 的 egress proxy：agent 容器所在的 internal network 沒有對外路由，所有對外 HTTPS 都經過 Ariel，以網域白名單過濾。整體設計見 `uran` 的 `docs/architecture.md`。

## 範圍

| 階段 | 做 | 不做 |
|---|---|---|
| P0 | Squid CONNECT 網域白名單、Squid 原生 access log (stdout＋TCP 送往稽核服務) | TLS 攔截、內容稽核 |
| P1 | `ssl_bump`＋Rust ICAP REQMOD server：記錄 request header (遮蔽 token) 與 body | 回應 body 稽核 |
| — | — | 套件層級過濾 (由 Portia 負責) |

## 請求流程 (P0)

```
agent ──HTTPS_PROXY──▶ Ariel (Squid :3128)
                         │ 1. 來源須在私有網段 (agent_net)
                         │ 2. port 須為 80／443；CONNECT 只允許 443
                         │ 3. 目的網域須在 allowlist (dstdomain -n，不查 DNS)
                         ├─ 通過 ──▶ 上游
                         └─ 拒絕 ──▶ 403 + X-Squid-Error: ERR_ACCESS_DENIED
```

## 安全設計

| 風險 | 做法 |
|---|---|
| 未設定白名單即放行 | image 內建空白名單，未掛載 allowlist 時全部拒絕 |
| 經 DNS 帶出資料 | `http_access` 不使用 `dst` 類 ACL，白名單判斷前不做 DNS 查詢 |
| 以 IP 繞過網域白名單 | `dstdomain -n`：目的地為 IP 時不反查 PTR，一律不符合 |
| 子網域、前後綴混淆 | `dstdomain` 精確比對；只有 `.` 開頭的項目才包含子網域 |
| 偽造 Host header | 只依 CONNECT 目標或請求網址判斷，不採用 Host header |
| 經非標準 port 建立通道 | CONNECT 只允許 443，其他請求只允許 80、443 |
| 洩漏 client 資訊 | `via off`、`forwarded_for delete`、隱藏版本字串 |
| proxy 被入侵後提權 | 以 `squid` 使用者執行、`cap_drop: ALL`、`no-new-privileges`、唯讀 root filesystem |
| 被外部網段使用 | 只接受私有網段來源 |
| 其他服務借用 proxy | Squid 監聽所有介面且接受所有私有網段；對外網路 (`outbound`) 只可接 egress，不可讓其他服務加入 |

## 已知限制

| 限制 | 影響 |
|---|---|
| 不做 TLS 攔截 (P0) | 只看得到 `host:port`，看不到 URL、header、body |
| 白名單網域可外洩資料 | 例如推送到白名單內的服務；P1 以 body 稽核偵測 |
| 白名單網域解析到內網也放行 | 不可加入萬用 DNS 網域 (`nip.io`、`sslip.io` 等) 或可由他人自訂 DNS 的網域 |
| 白名單變更需 `kill -HUP 1` | — |

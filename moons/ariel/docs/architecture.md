# 架構

agent 容器所在的 internal network 沒有對外路由，所有對外 HTTPS 都經過 Ariel，以網域白名單過濾。整體設計見 [uran 架構](../../../docs/architecture.md)。

## 範圍

| 做 | 不做 |
|---|---|
| Squid CONNECT 網域白名單、Squid 原生 access log (stdout＋TCP 送往稽核服務) | TLS 攔截、內容稽核 |
| — | 套件層級過濾 (由 Portia 負責) |

## 請求流程

```
agent ──HTTPS_PROXY──▶ Ariel (Squid :3128)
                         │ 1. 來源須在私有網段 (agent_net)
                         │ 2. port 須為 80／443；CONNECT 只允許 443
                         │ 3. 依 access.conf：來源 IP 對應的白名單須含目的網域 (dstdomain -n，不查 DNS)；
                         │    未掛載 access.conf 時為 allowlist
                         ├─ 通過 ──▶ 上游
                         └─ 拒絕 ──▶ 403 + X-Squid-Error: ERR_ACCESS_DENIED
```

## 安全設計

| 風險 | 做法 |
|---|---|
| 未設定白名單即放行 | image 內建空白名單，未掛載 allowlist 時全部拒絕；`access.conf` 沒有符合的規則時落到 `http_access deny all` |
| 冒用其他來源的白名單 | 依 TCP 來源 IP (`src`)，不採用 `X-Forwarded-For`；IP 的分配由部署端 (uran 的固定 IP) 保證 |
| 經 DNS 帶出資料 | `http_access` 不使用 `dst` 類 ACL，白名單判斷前不做 DNS 查詢 |
| 以 IP 繞過網域白名單 | `dstdomain -n`：目的地為 IP 時不反查 PTR，一律不符合 |
| 子網域、前後綴混淆 | `dstdomain` 精確比對；只有 `.` 開頭的項目才包含子網域 |
| 偽造 Host header | 只依 CONNECT 目標或請求網址判斷，不採用 Host header |
| 經非標準 port 建立通道 | CONNECT 只允許 443，其他請求只允許 80、443 |
| 洩漏 client 資訊 | `via off`、`forwarded_for delete`、隱藏版本字串 |
| proxy 被入侵後提權 | 以 `squid` 使用者執行、`cap_drop: ALL`、`no-new-privileges`、唯讀 root filesystem |
| 被外部網段使用 | 只接受私有網段來源 |
| 其他服務借用 proxy | Squid 監聽所有介面且接受所有私有網段；對外網路 (`outbound`) 只有 egress、portia、egress-oberon，agent 不在其上 ([網路](../../../docs/architecture.md#網路)) |

## 已知限制

| 限制 | 影響 |
|---|---|
| 不做 TLS 攔截 | 只看得到 `host:port`，看不到 URL、header、body |
| 白名單網域可外洩資料 | 例如推送到白名單內的服務。對策見 [allowlist 格式](configuration.md#allowlist-格式) |
| 白名單網域解析到內網也放行 | 可觸及 LAN；對策同上 |

# 設定

## 掛載點

| 路徑 | 必要 | 說明 |
|---|---|---|
| `/etc/squid/allowlist.txt` | 是 | 網域白名單，唯讀掛載；未掛載時使用內建的空白名單 (全部拒絕) |
| `/etc/squid/access.conf` | 否 | 放行規則，以 `include` 載入 (位置在 port 檢查之後、`http_access deny all` 之前)；未掛載時為 image 內建的 `http_access allow allowlist` |
| `/etc/squid/env/` | 否 | `access.conf` 引用的白名單檔 (uran 為每個 Environment 寫一個 `<名稱>.txt`，格式同 allowlist) |

`config/squid.conf` 已建入 image，不開放覆寫。

`access.conf` 只能用 `src` 與 `dstdomain -n` 的 ACL (不觸發 DNS)。uran 產生的內容 (每個 Environment 的固定 IP 對應自己的白名單；動態位址用 `allowlist`；其他來源沒有放行規則)：

```
acl uran_env_0 src 10.231.0.10/32
acl uran_env_0_domains dstdomain -n "/etc/squid/env/default.txt"
http_access allow uran_env_0 uran_env_0_domains
acl uran_dynamic src 10.231.0.128/25
http_access allow uran_dynamic allowlist
```

## 稽核接收端

部署端需提供 access log 的 TCP 接收端 ([格式](audit-log.md))。

| 項目 | 需求或行為 |
|---|---|
| 主機名稱 | `audit.invalid`：network alias，只接 egress 與稽核端所在的 network。保留網域 (RFC 2606) 不會被 DNS 轉送到外部，稽核端不在時紀錄不會送往外部主機 |
| 協定與 port | TCP 5140，換行分隔。不用 UDP：Squid 會暫存約 1.4 KB 才送出，最後幾筆會延遲或在停止時遺失 |
| 啟動時解析不到 | squid FATAL 結束，egress 不啟動 (fail closed) |
| 解析得到但未在監聽 | squid 重連並暫存，照常放行；部署端需讓 egress 等稽核端就緒再啟動 (例如 compose `depends_on: condition: service_healthy`) |
| 執行中中斷 | 每 0.5 秒重連，期間的紀錄暫存後補送；暫存滿時 `on-error=die` 終止 worker；中斷當下正在寫入的那一筆遺失，stdout 仍有完整紀錄 |
| 開發與測試 | `compose.yml` 的 `audit` service (busybox `nc`) |

## allowlist 格式

| 寫法 | 比對 |
|---|---|
| `github.com` | 只有 `github.com` |
| `.githubusercontent.com` | `githubusercontent.com` 及所有子網域 |
| `#` 開頭 | 註解 |

比對不分大小寫。範例見 [`config/allowlist.example.txt`](../config/allowlist.example.txt)。

| 規則 | 原因 |
|---|---|
| 只列需要的網域，避免 `.` 開頭的寬鬆項目 | 白名單網域本身就是外洩管道 |
| 不可加入萬用 DNS 網域 (`nip.io`、`sslip.io` 等) 或可由他人自訂 DNS 的網域 | 白名單網域解析到內網也會放行，可被用來觸及 LAN |

套用變更 (uran 以重建 egress 套用)：

```sh
podman compose exec egress kill -HUP 1
```

## 客戶端設定

agent 容器只接 internal network，並設定：

```sh
HTTPS_PROXY=http://egress:3128
HTTP_PROXY=http://egress:3128
```

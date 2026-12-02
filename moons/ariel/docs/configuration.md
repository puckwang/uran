# 設定

## 掛載點

| 路徑 | 必要 | 說明 |
|---|---|---|
| `/etc/squid/allowlist.txt` | 是 | 網域白名單，唯讀掛載；未掛載時使用內建的空白名單 (全部拒絕) |

`config/squid.conf` 已建入 image，不開放覆寫。

## 稽核接收端

| 項目 | 需求 |
|---|---|
| 主機名稱 | `audit.invalid` (network alias，只接 egress 與稽核端所在的 network) |
| 協定與 port | TCP 5140，接收換行分隔的 access log |
| 解析不到時 | egress 不啟動 (fail closed) |
| 未就緒或中斷時 | squid 重連並暫存，照常放行；部署端需保證啟動順序 (見 `docs/audit-log.md`) |
| 開發與測試 | `compose.yml` 的 `audit` service (busybox `nc`) |

## allowlist 格式

| 寫法 | 比對 |
|---|---|
| `github.com` | 只有 `github.com` |
| `.githubusercontent.com` | `githubusercontent.com` 及所有子網域 |
| `#` 開頭 | 註解 |

> 備註：比對不分大小寫。範例見 [`config/allowlist.example.txt`](../config/allowlist.example.txt)。

| 規則 | 原因 |
|---|---|
| 只列需要的網域，避免 `.` 開頭的寬鬆項目 | 白名單網域本身就是外洩管道 |
| 不可加入萬用 DNS 網域 (`nip.io`、`sslip.io` 等) | 白名單網域解析到內網也會放行，可被用來觸及 LAN |

套用變更：

```sh
podman compose exec egress kill -HUP 1
```

## 客戶端設定

agent 容器只接 internal network，並設定：

```sh
HTTPS_PROXY=http://egress:3128
HTTP_PROXY=http://egress:3128
```

被擋下的請求回 403，log 中為 `TCP_DENIED/403`。

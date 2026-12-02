# 稽核紀錄

## P0：Squid access log

同一份紀錄輸出到兩處，一行一筆，格式為 Squid 預設的 `squid` logformat：

| 目的地 | 用途 | 備註 |
|---|---|---|
| 容器 stdout | 除錯、補查 | 容器重建後消失 |
| `tcp://audit.invalid:5140` | 稽核服務 (例如 uran 的 Prospero) 長期保存與統計 | 部署端需在 egress 所在的 network 提供 alias `audit.invalid` 的 TCP 接收端 |

| 情況 | 行為 |
|---|---|
| 啟動時解析不到 `audit.invalid` | squid FATAL 結束，不提供 egress (fail closed) |
| 解析得到但沒有在監聽 (稽核端未就緒) | squid 重連並暫存，照常放行；部署端應讓 egress 等稽核端就緒再啟動 (例如 compose `depends_on: condition: service_healthy`) |
| 執行中稽核端中斷 | squid 每 0.5 秒重連，期間的紀錄暫存後補送；暫存滿時 `on-error=die` 終止 worker；中斷當下正在寫入的那一筆會遺失，stdout 仍有完整紀錄 |
| 名稱用 `.invalid` 的原因 | 保留網域 (RFC 2606) 不會被 DNS 轉送到外部解析，稽核端不在時紀錄不會送往外部主機 |
| 不用 `udp://` 的原因 | Squid 會暫存約 1.4 KB 才送出，最後幾筆會延遲或在停止時遺失 |

欄位：

| 欄位 | 說明 |
|---|---|
| 時間 | Unix 時間 (秒，含毫秒) |
| 耗時 | 毫秒 |
| 來源 IP | agent 容器 |
| 結果／狀態碼 | 例：`TCP_TUNNEL/200`、`TCP_DENIED/403` |
| bytes | 回給 client 的大小 |
| method | `CONNECT`、`GET` 等 |
| 目的地 | CONNECT 為 `host:port`，其他為網址 |

```sh
podman compose logs egress | grep TCP_DENIED   # 被擋的請求
```

## P1：JSON Lines

由 ICAP server 寫入，欄位與 Portia 共用 `ts`、`client_ip`、`method`、`decision`、`reason`、`status`、`duration_ms` 等名稱，並記錄 request header (遮蔽 token) 與 body 的 sha256、大小、是否截斷。實作時補齊本節。

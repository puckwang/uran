# 開發環境

建置與測試都在容器內進行，主機只需要 Podman 或 Docker。設定見 [`compose.yml`](../compose.yml)。

## 服務

| 服務 | profile | 用途 |
|---|---|---|
| `egress` | 預設 | proxy 本體，掛載範例白名單 |
| `egress-test` | `smoke` | 掛載 [`tests/allowlist.txt`](../tests/allowlist.txt) 的 proxy |
| `egress-empty` | `smoke` | 未掛載 allowlist 的 proxy，驗證 fail closed |
| `audit`、`audit-empty` | 預設、`smoke` | 稽核接收端 (busybox `nc`，alias `audit.invalid`)，`audit` 只接 `audit` network，把 log 寫入 `audit-test` volume |
| `egress-noaudit` | `smoke` | 沒有稽核端的 proxy，驗證啟動失敗 (fail closed) |
| `target` | `smoke` | 測試目標 (busybox httpd)，以 alias 代表各種網域 |
| `smoke` | `smoke` | 執行 [`tests/bypass.sh`](../tests/bypass.sh) |

> 備註：以下指令以 `podman compose` 為例，換成 `docker compose` 相同。測試全部在 internal network 內進行，不連外。

## 常用指令

| 目的 | 指令 |
|---|---|
| 建置 (含 `squid -k parse`) | `podman compose --profile smoke build` |
| 繞過測試 | `podman compose --profile smoke run --rm smoke` |
| 測試後清除 | `podman compose --profile smoke down -v` |

## 繞過測試

判斷依據：Squid 拒絕時回應帶有 `X-Squid-Error: ERR_ACCESS_DENIED`；放行時回上游或 CONNECT 200；其他 Squid 錯誤頁 (例如連線失敗) 視為失敗。

| 類別 | 案例 |
|---|---|
| 基本 | 白名單網域 CONNECT 與 GET 放行、白名單外拒絕 |
| 名稱變形 | 大小寫、子網域、前綴與後綴、結尾 `.`、百分比編碼、userinfo、IP |
| header 混淆 | Host header 偽造為白名單網域 |
| port | CONNECT 非 443、GET 非 80／443 |
| 隔離 | internal network 沒有 default route |
| fail closed | 未掛載 allowlist 時全部拒絕；沒有稽核端時 egress 不啟動 |
| 稽核 | 放行與拒絕 (網域、IP、port、含本次標記的最後一筆) 都即時出現在稽核端；client 連不到稽核端 |

新增案例：在 `tests/bypass.sh` 以 `check allow|deny "<說明>" "<原始請求>"` 加入；需要新的網域時，加到 `compose.yml` 中 `target` 的 aliases 與 `tests/allowlist.txt`，並更新上表。

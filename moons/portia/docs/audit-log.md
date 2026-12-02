# 稽核紀錄

每個打到 `/{eco}/...` 的請求都會留下一筆紀錄，包括被拒絕、找不到路由、上游失敗的請求；`/healthz` 不記錄。

## 輸出

| 輸出 | 設定 | 說明 |
|---|---|---|
| stdout | `audit.stdout = true` | 只有稽核紀錄，程式 log 走 stderr |
| 檔案 | `audit.dir = "/var/log/portia"` | 每日一檔 `audit-YYYY-MM-DD.jsonl`，以 UTC 分日，append 寫入；`audit.retention_days` 設定保留天數 |

> 備註：兩者可同時開啟。格式為 JSON Lines，一行一筆。紀錄交給背景寫入，佇列上限 10 萬筆；佇列滿或寫入失敗時 `/healthz` 回 503，需重啟才恢復。關閉時會等所有紀錄寫完。

## 欄位

| 欄位 | 型別 | 說明 | 備註 |
|---|---|---|---|
| `ts` | string | 請求開始時間 | RFC 3339，UTC |
| `request_id` | string | 請求 ID | |
| `client_ip` | string | 來源 IP | `trust_forwarded` 開啟時取 `X-Forwarded-For` 最後一個值 |
| `user_agent` | string? | 客戶端 User-Agent | |
| `method` | string | HTTP method | |
| `path` | string | 請求路徑 | 含 query |
| `ecosystem` | string? | `npm`、`nuget`、`pypi` | |
| `kind` | string | `metadata`、`download`、`other` | |
| `package` | string? | 套件名稱 | 正規化後 |
| `version` | string? | 版本 | 能辨識時才有 |
| `upstream` | string? | 實際請求的上游網址 | |
| `decision` | string | `allow`、`deny` | |
| `reason` | string | 決策原因 | 見下表 |
| `upstream_status` | number? | 上游狀態碼 | 未請求上游時為 null |
| `status` | number | 回給客戶端的狀態碼 | |
| `bytes` | number | 回給客戶端的 body 大小 | |
| `sha256` | string? | 回給客戶端的 body 的 sha256 | 套件檔即為檔案 hash |
| `complete` | bool | 回應是否完整送出 | |
| `duration_ms` | number | 從收到請求到回應送完的毫秒數 | |

## `reason`

| 值 | decision | 狀態碼 | 說明 |
|---|---|---|---|
| `allowlisted` | allow | 上游 | 在白名單內 |
| `record-mode` | allow | 上游 | 不在白名單，但為 `record` 模式 |
| `learn-mode` | allow | 上游 | 不在白名單，但在學習模式期間 (`learn.until_unix` 之前) |
| `not-package-scoped` | allow | 上游 | 非特定套件的請求 |
| `stream-interrupted` | allow | 上游 | 套件檔傳送中斷 |
| `upstream-unreachable` | allow | 502 | 上游連線失敗 |
| `upstream-body-error` | allow | 502 | 讀取上游 metadata 失敗 |
| `metadata-too-large` | allow | 502 | 上游 metadata 超過 64 MB |
| `redirect-outside-proxy` | allow | 502 | 上游 redirect 到 proxy 以外的位置 |
| `metadata-not-utf8` | allow | 502 | `enforce` 模式下 metadata 不是 UTF-8，無法改寫網址 |
| `not-allowlisted` | deny | 403 | `enforce` 模式下不在白名單 |
| `unattributed-request` | allow、deny | 上游、403 | 辨識不出套件且不是索引；`enforce` 模式下拒絕 |
| `method-not-allowed` | deny | 405 | 非 GET、HEAD |
| `audit-unavailable` | deny | 503 | `enforce` 模式下稽核紀錄無法寫入 |
| `unknown-ecosystem` | deny | 404 | 路徑前綴不認得 |
| `no-upstream-route` | deny | 404 | 路徑無對應上游，或 host 不在 `hosts` |

## 範例

```json
{"ts":"2026-10-28T01:23:45.678Z","request_id":"9f3c…","client_ip":"10.0.0.5","user_agent":"npm/10.9.0 node/v22.11.0 linux x64","method":"GET","path":"/npm/react/-/react-19.0.0.tgz","ecosystem":"npm","kind":"download","package":"react","version":"19.0.0","upstream":"https://registry.npmjs.org/react/-/react-19.0.0.tgz","decision":"allow","reason":"record-mode","upstream_status":200,"status":200,"bytes":72315,"sha256":"…","complete":true,"duration_ms":84}
```

## 常用查詢

| 目的 | 指令 |
|---|---|
| 實際安裝過的套件與版本 | `jq -r 'select(.kind=="download" and .complete) \| [.ecosystem,.package,.version] \| @tsv' audit-*.jsonl \| sort -u` |
| 建白名單用：`record` 模式下會被擋的套件 | `jq -r 'select(.reason=="record-mode") \| [.ecosystem,.package] \| @tsv' audit-*.jsonl \| sort -u` |
| 學習模式期間用到的套件 | `jq -r 'select(.reason=="learn-mode") \| [.ecosystem,.package] \| @tsv' audit-*.jsonl \| sort -u` |
| 被拒絕的請求 | `jq 'select(.decision=="deny")' audit-*.jsonl` |

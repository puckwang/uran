# 稽核紀錄

每個打到 `/{eco}/...` 的請求都留下一筆紀錄，包括被拒絕、找不到路由、上游失敗，以及客戶端沒等到回應就斷線的請求。`/healthz` 不記錄。

## 輸出

格式為 JSON Lines，一行一筆。輸出到 stdout、每日檔案或兩者，見[設定](configuration.md#audit)。

| 項目 | 行為 |
|---|---|
| stdout | 只有稽核紀錄，程式 log 走 stderr |
| 寫入 | 背景寫入，佇列上限 10 萬筆 |
| | 關閉時等所有紀錄寫完 |
| 稽核檔寫不進去 | 保留那一筆，每秒重試；補寫成功後自動恢復 (刪除或清空當天的檔案以騰出空間也可以) |
| 紀錄遺失 (佇列滿、stdout 寫入失敗) | 要重啟才恢復 |
| 上面兩種情形恢復前 | `/healthz` 回 503 |
| | `enforce` 模式的請求一律回 503，reason 為 `audit-unavailable` |

## 欄位

| 欄位 | 型別 | 說明 | 備註 |
|---|---|---|---|
| `ts` | string | 請求開始時間 | RFC 3339，UTC |
| `request_id` | string | 請求 ID | |
| `client_ip` | string | 來源 IP | 見 [`trust_forwarded`](configuration.md#server) |
| `client_name` | string \| null | 來源 IP 符合的 [`[[clients]]`](configuration.md#clients) 名稱 | 不符時為 null |
| `user_agent` | string? | 客戶端 User-Agent | |
| `method` | string | HTTP method | |
| `path` | string | 請求路徑 | 含 query |
| `ecosystem` | string? | `npm`、`nuget`、`pypi` | |
| `kind` | string | `metadata`、`download`、`other` | |
| `package` | string? | 套件名稱 | 正規化後 |
| `version` | string? | 版本 | 能辨識時才有 |
| `upstream` | string? | 實際請求的上游網址 | 不含帳密 |
| `upstream_name` | string? | 實際請求的上游名稱 | 只有設定 [`upstreams`](configuration.md#npmupstreamsnugetupstreams) 的生態系有 |
| | | | 查詢擁有者失敗時為失敗的那個上游 |
| `deferred_upstreams` | string[] | 因 redirect 到公有 registry 而略過、改查下一個的上游名稱 | 只有 [`public_redirect = "next"`](configuration.md#npmupstreamsnugetupstreams) 的上游，依查詢順序；沒有時為 `[]` |
| `decision` | string | `allow`、`deny` | |
| `reason` | string | 決策原因 | 見下表 |
| `upstream_status` | number? | 上游狀態碼 | 未請求上游時為 null |
| `status` | number | 回給客戶端的狀態碼 | 回應前就斷線時為 0 |
| `bytes` | number | 回給客戶端的 body 大小 | |
| `sha256` | string? | 回給客戶端的 body 的 sha256 | 套件檔即為檔案 hash |
| `complete` | bool | 回應是否完整送出 | |
| `duration_ms` | number | 從收到請求到回應送完的毫秒數 | |

## `reason`

| 值 | decision | 狀態碼 | 說明 |
|---|---|---|---|
| `allowlisted` | allow | 上游 | 在白名單內 |
| `record-mode` | allow | 上游 | 不在白名單，但為 `record` 模式 |
| `learn-mode` | allow | 上游 | 不在白名單，但在 `learn.until_unix` 之前的學習模式期間 |
| `not-package-scoped` | allow | 上游 | 非特定套件的請求 |
| `stream-interrupted` | allow | 上游 | 套件檔傳送中斷，含 Portia 停止時還沒傳完的 |
| `client-disconnected` | allow | 0 | 客戶端在 Portia 回應前斷線；請求可能已送到上游，`complete` 為 false |
| `upstream-unreachable` | allow | 502 | 上游連線失敗 |
| `upstream-body-error` | allow | 502 | 讀取上游 metadata 失敗 |
| `metadata-too-large` | allow | 502 | 上游 metadata 超過 64 MB |
| `metadata-timeout` | allow | 502 | 上游 metadata 300 秒內沒讀完 |
| `metadata-busy` | allow | 503 | 處理中的 metadata 太多，等了 300 秒 |
| `redirect-outside-proxy` | allow | 502 | 上游 redirect 到 proxy 以外的位置 |
| `metadata-not-utf8` | allow | 502 | `enforce` 模式下 metadata 不是 UTF-8，無法改寫網址 |
| `not-allowlisted` | deny | 403 | `enforce` 模式下不在白名單 |
| `upstream-probe-failed` | allow | 502 | `upstreams`：查詢套件的擁有者時，上游回 404 以外的錯誤 |
| | | | `upstream_status` 為該狀態碼 |
| `upstream-auth-failed` | allow | 502 | `upstreams`：上游回 401、403 |
| `upstream-error` | allow | 502 | `upstreams`：上游回 5xx，不轉送 body |
| | | | `upstream_status` 為該狀態碼 |
| `index-not-allowed` | deny | 403 | `upstreams`：`-/ping` 以外的 npm 索引請求，含根路徑 |
| `upstream-index-failed` | allow | 502 | `upstreams`：NuGet 上游的 service index 讀不到或格式不符 |
| `upstream-resource-missing` | allow | 502 | `upstreams`：NuGet 上游的 service index 沒有需要的資源，或資源不在該上游的範圍內 |
| `outside-upstream-scope` | allow | 502 | `upstreams`：網址不在該上游的範圍內，未送出 |
| `package-not-found` | allow | 404 | `upstreams`：所有上游都沒有這個套件 |
| `unattributed-request` | allow、deny | 上游、403 | 辨識不出套件且不是索引 |
| | | | `enforce` 模式下拒絕 |
| | | | 設定 `upstreams` 的生態系一律拒絕 |
| `method-not-allowed` | deny | 405 | 非 GET、HEAD |
| `audit-unavailable` | deny | 503 | `enforce` 模式下稽核紀錄無法寫入 |
| `unknown-ecosystem` | deny | 404 | 路徑前綴不認得 |
| `no-upstream-route` | deny | 404 | 路徑無對應上游，或 host 不在 `hosts` |

## 範例

```json
{"ts":"2026-10-28T01:23:45.678Z","request_id":"9f3c…","client_ip":"10.0.0.5","client_name":null,"user_agent":"npm/10.9.0 node/v22.11.0 linux x64","method":"GET","path":"/npm/react/-/react-19.0.0.tgz","ecosystem":"npm","kind":"download","package":"react","version":"19.0.0","upstream":"https://registry.npmjs.org/react/-/react-19.0.0.tgz","upstream_name":null,"deferred_upstreams":[],"decision":"allow","reason":"record-mode","upstream_status":200,"status":200,"bytes":72315,"sha256":"…","complete":true,"duration_ms":84}
```

## 常用查詢

| 目的 | 指令 |
|---|---|
| 實際安裝過的套件與版本 | `jq -r 'select(.kind=="download" and .complete) \| [.ecosystem,.package,.version] \| @tsv' audit-*.jsonl \| sort -u` |
| 建白名單用：`record` 模式下會被擋的套件 | `jq -r 'select(.reason=="record-mode") \| [.ecosystem,.package] \| @tsv' audit-*.jsonl \| sort -u` |
| 學習模式期間用到的套件 | `jq -r 'select(.reason=="learn-mode") \| [.ecosystem,.package] \| @tsv' audit-*.jsonl \| sort -u` |
| 因 redirect 改查其他上游的套件 | `jq -r 'select(.deferred_upstreams \| length > 0) \| [.ecosystem,.package,(.deferred_upstreams\|join(",")),.upstream_name] \| @tsv' audit-*.jsonl \| sort -u` |
| 被拒絕的請求 | `jq 'select(.decision=="deny")' audit-*.jsonl` |

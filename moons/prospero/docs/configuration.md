# 設定

## image 內容

| 路徑 | 內容 |
|---|---|
| `/otelcol-contrib` | OpenTelemetry Collector contrib，為 entrypoint |
| `/prospero` | 靜態連結的報表與健康檢查程式 |
| `/etc/prospero/egress.yaml`、`telemetry.yaml` | collector 設定，以 `--config` 選擇 |
| `/var/log/prospero/{claude,egress}` | 稽核目錄，uid 10001 擁有 |

## collector

| 設定 | 接收 | `file` 輸出 | 獨立 volume 的掛載點 |
|---|---|---|---|
| `egress.yaml` | `tcplog` `0.0.0.0:5140` | `/var/log/prospero/egress/egress.jsonl` | `/var/log/prospero/egress` |
| `telemetry.yaml` | `otlp` HTTP `0.0.0.0:4318` | `/var/log/prospero/claude/claude.jsonl` | `/var/log/prospero/claude` |

- `otlp` 的請求 ≤ 512 KiB。
- 掛載點由該 collector 讀寫，報表唯讀。

| 項目 | 值 | 說明 |
|---|---|---|
| 健康檢查 | `127.0.0.1:13133` | 只給容器內 healthcheck |
| 輪替 | 100 MB | 備份檔與原檔同目錄，報表一併讀取 |
| 備份數 | egress 不限 | |
| | telemetry 最多 50 份 | 約 5 GB |
| 保存期限 | 90 天，`max_days` | 刪除輪替後超過 90 天的備份 |
| | | 寫入中的檔案滿 100 MB 輪替後才會被計算 |
| | | 寫入中的檔案可能含更早的紀錄 |
| | | Portia 以 `audit.retention_days` 設定 |
| flush | 1 秒 | |
| collector 自身 metrics | 關閉 | |

## 報表

```sh
prospero report [--since today|week|all|YYYY-MM-DD] [--until YYYY-MM-DD] [--tz +HHMM] \
                [--section LIST] [--limit N] [--json] [--worker-stdin] [--worker-unreadable]
```

| 參數 | 預設 | 說明 |
|---|---|---|
| `--since` | `today` | `today`：當地今天 00:00 |
| | | `week`：當地本週一 00:00 |
| | | `all` |
| | | 或日期 |
| `--until` | 現在 | 該日結束，含該日 |
| `--tz` | `+0000` | 固定位移，`+0800` 或 `+08:00` |
| | | uran 會傳入主機時區 |
| `--section` | 除 `prompts`、`requests` 外全部 | `summary,tools,bash,rejected,prompts,hosts,denied,packages,worker,requests` |
| `--limit` | `20` | 每個列表的筆數，1–10000 |
| `--json` | 關 | 改輸出 JSON |
| `--worker-stdin` | 關 | 由 stdin 讀 worker 稽核 JSONL |
| | | 目前 uran 不傳入；沒有傳入時，表格不列 worker 的摘要與段落 (`--json` 的欄位不變) |
| `--worker-unreadable` | 關 | 摘要標示「worker (未讀取)」 |

`--json` 的 `packages.downloaded` 列出完整送達的下載 (失敗的在 `packages.failed`，沒有時間與來源)，依次數排序，最多 `--limit` 筆：

| 欄位 | 說明 |
|---|---|
| `ecosystem` | 生態系 |
| `package` | 套件 |
| `version` | 版本，沒有時為 `-` |
| `count` | 下載次數 |
| `first_ms`、`last_ms` | 區間內第一次與最後一次下載的時間 (epoch 毫秒) |
| `clients` | 下載的來源：Portia 稽核的 `client_name`，也就是 uran 的 Environment |
| | 依名稱排序、最多 20 個 |
| | 沒有 `client_name` 的不列 |

`--json` 的 `requests` 最多 `--limit` 筆；`requests_total` 為區間內全部 API 請求的合計 (`count`、`cost_usd` 與四種 token)。

uran 的套件學習模式以 `packages.downloaded` 彙整每個學到的套件 ([WebUI](../../../docs/web/screens.md))。

| 環境變數 | 預設 |
|---|---|
| `PROSPERO_CLAUDE_DIR` | `/var/log/prospero/claude` |
| `PROSPERO_EGRESS_DIR` | `/var/log/prospero/egress` |
| `PROSPERO_PORTIA_DIR` | `/var/log/portia` |

### 逐筆紀錄 (WebUI)

```sh
prospero records --kind summary|tools|rejected|hosts|packages --days N [--q TEXT] [--agent NAME] [--outcome failed|blocked|denied] [--page N] [--size 20|50|100] --secrets-stdin
```

- `--secrets-stdin`：必填
    - stdin 一行 `{"secrets":["…"]}`，內容是 uran 遮蔽的秘密
    - 最多 8 MiB，只接受這個鍵與字串
    - 每個欄位先把秘密換成 `[secret]`，長的先換
    - 換完才比對 `--q`、`--agent` 與計算 `total`，不能以關鍵字逐字探測秘密
    - 沒有或格式不符時 exit 2
- `--kind`：必填，沒有 prompt
    - `summary` 輸出報表 JSON 的 `summary`
- `--days`：必填，1–90
    - 範圍是現在往前 N × 24 小時
- `--q`：0–100 個字元
    - 含控制、bidi、零寬等字元時拒絕
    - 不分大小寫比對所有欄位
- `--agent`：依 agent 名稱規則 `[a-z][a-z0-9-]{0,31}`，完全相等
    - `--kind` 不是 `tools`、`rejected` 時指定就拒絕
    - `hosts` 只有來源 IP
- `--page`：1–1000，預設 1
- `--size`：20、50、100，預設 50
- **共通**：每個參數最多一次
    - 數字只接受十進位，不可有 `+`、前導 0、空白
    - 不合格時 exit 2，不輸出資料

輸出 `{"total":N,"entries":[{ms,agent,name,group,detail,outcome}]}`，新到舊排列。

- `packages`：`agent` 為 Environment，沒有時空白
    - `outcome`：`allow`、`deny:<原因>`、`failed:<原因>`
    - `failed`：Portia 放行，但狀態碼 ≥ 400 或傳送中斷；原因為 Portia 的 [`reason`](../../portia/docs/audit-log.md#reason)，上游直接回 4xx 時為 `upstream-status`
- 每個欄位遮蔽秘密、清除危險字元並截斷，detail 截到 1000 字元。
- JSON 再以 `\uXXXX` 改寫。
- Task、Agent tool 的 detail 只有 `description`、`subagent_type`，不含給 subagent 的 prompt。
- uran 以 `compose run --name <每次不同> --entrypoint /prospero audit-report records …` 執行，逾時時以名稱移除容器。

`prospero health [HOST:PORT]`：collector 健康檢查，預設 `127.0.0.1:13133`。image 沒有 shell，compose healthcheck 用它。

## Claude Code 端設定

由 uran 的 managed-settings 提供。

| 變數 | 值 |
|---|---|
| `CLAUDE_CODE_ENABLE_TELEMETRY` | `1` |
| `OTEL_LOGS_EXPORTER` | `otlp` |
| `OTEL_METRICS_EXPORTER`、`OTEL_TRACES_EXPORTER` | `none` |
| `OTEL_LOGS_EXPORT_INTERVAL` | `1000`，單位毫秒 |
| `OTEL_EXPORTER_OTLP_PROTOCOL` | `http/json` |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | `http://telemetry:4318` |
| `OTEL_LOG_TOOL_DETAILS` | `1`，記錄 tool 參數 |
| `OTEL_LOG_USER_PROMPTS` | `1`，記錄 prompt |

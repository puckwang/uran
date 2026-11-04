# 設定

## image 內容

| 路徑 | 內容 |
|---|---|
| `/otelcol-contrib` | OpenTelemetry Collector contrib (entrypoint) |
| `/prospero` | 報表與健康檢查程式 (靜態連結) |
| `/etc/prospero/egress.yaml`、`telemetry.yaml` | collector 設定，以 `--config` 選擇 |
| `/var/log/prospero/{claude,egress}` | 稽核目錄，uid 10001 擁有 |

## collector

| 設定 | 接收 | 輸出 | 健康檢查 |
|---|---|---|---|
| `egress.yaml` | `tcplog` `0.0.0.0:5140` | `file`：`/var/log/prospero/egress/egress.jsonl` | `127.0.0.1:13133` (只給容器內 healthcheck) |
| `telemetry.yaml` | `otlp` HTTP `0.0.0.0:4318`，請求 ≤ 512 KiB | `file`：`/var/log/prospero/claude/claude.jsonl` | `127.0.0.1:13133` (只給容器內 healthcheck) |

| 掛載點 | 給誰 | 說明 |
|---|---|---|
| `/var/log/prospero/egress` | egress (讀寫)、報表 (唯讀) | 獨立 volume |
| `/var/log/prospero/claude` | telemetry (讀寫)、報表 (唯讀) | 獨立 volume |

| 項目 | 值 | 說明 |
|---|---|---|
| 輪替 | 100 MB；egress 不限備份數，telemetry 最多 50 份 (約 5 GB) | 備份檔與原檔同目錄，報表一併讀取 |
| 保存期限 | 90 天 (`max_days`) | 刪除輪替後超過 90 天的備份；寫入中的檔案要等輪替 (滿 100 MB) 後才會被計算，可能含更早的紀錄 |
| flush | 1 秒 | |
| collector 自身 metrics | 關閉 | |

## 報表

```sh
prospero report [--since today|week|all|YYYY-MM-DD] [--until YYYY-MM-DD] [--tz +HHMM] \
                [--section LIST] [--limit N] [--json] [--worker-stdin] [--worker-unreadable]
```

| 參數 | 預設 | 說明 |
|---|---|---|
| `--since` | `today` | `today`：當地今天 00:00；`week`：當地本週一 00:00；`all`；或日期 |
| `--until` | 現在 | 該日 (含) 結束 |
| `--tz` | `+0000` | 固定位移，`+0800` 或 `+08:00`；uran 會傳入主機時區 |
| `--section` | 除 `prompts` 外全部 | `summary,tools,bash,rejected,prompts,hosts,denied,packages,worker` |
| `--limit` | `20` | 每個列表的筆數，1–10000 |
| `--json` | 關 | 改輸出 JSON |
| `--worker-stdin` | 關 | 由 stdin 讀 worker 稽核 JSONL (目前 uran 不傳入) |
| `--worker-unreadable` | 關 | 摘要標示「worker (未讀取)」 |

| 環境變數 | 預設 |
|---|---|
| `PROSPERO_CLAUDE_DIR` | `/var/log/prospero/claude` |
| `PROSPERO_EGRESS_DIR` | `/var/log/prospero/egress` |
| `PROSPERO_PORTIA_DIR` | `/var/log/portia` |

`prospero health [HOST:PORT]`：collector 健康檢查 (預設 `127.0.0.1:13133`)，供 compose healthcheck 使用 (image 沒有 shell)。

## Claude Code 端設定 (由 uran 的 managed-settings 提供)

| 變數 | 值 |
|---|---|
| `CLAUDE_CODE_ENABLE_TELEMETRY` | `1` |
| `OTEL_LOGS_EXPORTER`、`OTEL_METRICS_EXPORTER` | `otlp`、`none` |
| `OTEL_EXPORTER_OTLP_PROTOCOL` | `http/json` |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | `http://telemetry:4318` |
| `OTEL_LOG_TOOL_DETAILS`、`OTEL_LOG_USER_PROMPTS` | `1` (記錄 tool 參數與 prompt) |

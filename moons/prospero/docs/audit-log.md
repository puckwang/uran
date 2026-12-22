# 稽核紀錄

## 檔案

| 檔案 | 格式 |
|---|---|
| `claude/claude*.jsonl` | 每行一個 OTLP `ExportLogsServiceRequest` JSON，由 collector file exporter 輸出 |
| `egress/egress*.jsonl` | 同上 |
| | 每筆 log record 的 `body.stringValue` 是一行 [Squid access log](#squid-access-log) |
| Portia `audit-YYYY-MM-DD.jsonl` | 見 [Portia 的 audit-log](../../portia/docs/audit-log.md) |
| worker 稽核，經 stdin | 以 `--worker-stdin` 傳入，見 [uran worker 稽核](#uran-worker-稽核) |

## 報表使用的 Claude Code 事件

| 事件 `event.name` | 使用欄位 |
|---|---|
| `tool_result` | `tool_name`、`success`、`tool_input`、`session.id` |
| `tool_decision`，只取 `decision=reject` | `tool_name`、`source`、`tool_input` |
| `user_prompt` | `prompt` |
| `api_request` | `model`、`cost_usd`、`input_tokens`、`output_tokens`、`cache_read_tokens`、`cache_creation_tokens`、`duration_ms`、`session.id` (原始值，只在 `--section requests` 輸出) |

- `tool_result` 的 `tool_input`，Bash 取 `command`。
- `tool_result` 的 `tool_input`，Task、Agent 只取 `description`、`subagent_type`，不含 prompt。
- uran 的 `agent.audit_source = "hook"` 時，同樣格式的紀錄由 uran 的稽核 hook 送出 (resource 帶 `uran.audit=hook`)；拒絕為 `tool_decision`，`source` 是 `config` (deny 規則、沒人能核准)、`user_reject`、`auto_mode` 或 `unknown` (推不出原因)。

| 欄位 | 來源 |
|---|---|
| 時間 | `timeUnixNano`，沒有時取 `observedTimeUnixNano` |
| 專案 | resource attribute `uran.project` |
| | uran 經 `OTEL_RESOURCE_ATTRIBUTES` 設為 agent 名稱 |

## uran worker 稽核

每行一個 JSON 物件，`source` 要是 `worker`。其他行計入「無法解析」。

| 欄位 | 說明 |
|---|---|
| `ts` | RFC 3339 UTC，格式為 `…Z` |
| `event` | `job_start`、`job_end`、`job_retry`、`job_ignored`、`trigger_ignored`、`trigger_expired`、`action`、`abort`、`container_start_failed`、`gitlab_error` 等 |
| `job`、`project_id`、`iid` | job ID 與 MR |
| `result`／`decision`／`end` | 報表的「結果」欄，依事件取第一個存在的 |
| `reason`／`error` | 報表的「原因」欄 |

- **略過**：成功的 `action`、`worker_start`、`worker_stop`
- **摘要計數**：job 數為 `job_start` 筆數
    - 失敗數為 `job_end` 中 `result=failed` 的筆數
- **結尾行**：資料後要有 `{"source":"uran","event":"end","bytes":N}`，N 為之前的資料 bytes
    - 沒有結尾行或 bytes 不符時，摘要標示「worker (傳輸不完整)」，不會靜默顯示 0 筆
- **大小上限**：stdin 資料 64 MiB，不含結尾行
    - 超過時其餘不讀並標示
    - 單行 64 KiB

## Squid access log

`squid` logformat：`時間 耗時 client 結果/狀態 bytes method 目的地 …`。`結果` 為 `TCP_DENIED`、`NONE*` 時視為封鎖，其餘為放行。

## 常用查詢

`uran audit` 的用法見 [CLI](../../../docs/cli/README.md)。以下指令在 uran 根目錄執行。

| 目的 | 指令 |
|---|---|
| 今天的摘要 | `uran audit` |
| 本週被封鎖的網站 | `uran audit --since week --section denied` |
| 本週每次 API 請求的金額與 token (供分析) | `uran audit --since week --section requests --json --limit 10000` |
| 本週 API 請求的合計 | 同上，取 `requests_total`；不受 `--limit` 限制 |
| 某日執行的 Bash 指令 | `uran audit --since 2026-11-04 --until 2026-11-04 --section bash --limit 100` |
| 匯出 JSON | `uran audit --since week --json` |

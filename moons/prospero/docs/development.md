# 開發環境

`podman compose` 可換成 `docker compose`。冒煙測試以 `ENGINE=docker` 切換。

| 目的 | 指令 |
|---|---|
| 單元與整合測試 | `podman compose --profile dev run --rm dev` |
| 冒煙測試 | `podman compose build egress && sh tests/smoke.sh` |
| 報表 | `podman compose --profile report run --rm report --since week` |

## 服務

| 服務 | profile | 用途 |
|---|---|---|
| `egress` | 預設 | Squid log 接收端，alias `audit.invalid` |
| `telemetry` | 預設 | Claude Code OTLP 接收端 |
| `report` | `report` | 報表，唯讀掛載、無網路 |
| `dev` | `dev` | Rust 工具鏈，編譯與測試 |
| `ariel-sim` | `smoke` | 模擬 Ariel，在 `egress-net` 送 Squid log |
| `agent-sim` | `smoke` | 模擬 agent，在 `agent-net` 送 OTLP |
| | | 嘗試連 `audit.invalid:5140` 偽造網站紀錄 |
| | | 送超大請求 |

## 測試案例

| 測試 | 案例 |
|---|---|
| `src/time.rs` | 日期換算：以 `date -u` 驗算的固定值、±80 萬天往返 |
| | 閏年、時區位移、today／week 區間 |
| `src/source.rs` | 實際 Claude Code 2.1.318 事件、tool_result／tool_decision |
| | Squid 各結果、userinfo 去除、非 ASCII 時間不 panic |
| | Portia、格式錯誤 |
| `src/report.rs` | 控制字元與 bidi 清除、JSON 跳脫、`\|` 跳脫、排序 |
| | 只讀 `.jsonl` 一般檔案，不跟隨 symlink |
| | 權限錯誤、無效 UTF-8 不吞掉後續行 |
| `tests/report.rs` | 完整報表數值、時區分日、負時區、JSON、來源不存在 |
| | Markdown 與 JSON 的終端機注入 |
| | 網址路徑不外露 |
| `tests/smoke.sh` | 真實 collector 接收與寫檔、報表 |
| | agent 無法連到 `audit.invalid:5140`、偽造紀錄不入報表 |
| | 超過 512 KiB 被拒、agent 連不到 health port |
| | report 無網路、健康檢查 |

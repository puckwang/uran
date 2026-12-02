# Prospero

Uran System 的稽核衛星：保存 agent 做過的事，產出本日、本週的報表。

> 備註：名稱取自《暴風雨》的魔法師 Prospero，egress proxy [Ariel](../ariel) 是替他傳訊的精靈。

```
Claude Code ──OTLP/HTTP──▶ telemetry ─┐
Ariel (Squid) ──TCP──────▶ egress ────┼──▶ audit volume (JSONL) ──▶ prospero report
Portia ──────────────────────────────── portia-audit volume ───────┘
```

| 報表區塊 | 內容 |
|---|---|
| `summary` | tool 呼叫、拒絕、prompt、對外連線、套件請求的數量 |
| `tools`、`bash` | 各 tool 次數與失敗數、最常執行的 Bash 指令 |
| `rejected` | 被權限規則拒絕的 tool 呼叫與參數 |
| `prompts` | 使用者 prompt (預設不顯示) |
| `hosts`、`denied` | 放行與被封鎖的網站 (只記 host) |
| `packages` | 下載過的套件與被拒絕的套件 |

## 文件

| 文件 | 內容 |
|---|---|
| [架構](docs/architecture.md) | 資料流、安全設計、已知限制 |
| [設定](docs/configuration.md) | collector 設定、掛載點、報表參數 |
| [稽核紀錄](docs/audit-log.md) | 檔案格式與欄位 |
| [開發環境](docs/development.md) | 測試與冒煙測試 |

## 授權

[Apache-2.0](../../LICENSE)

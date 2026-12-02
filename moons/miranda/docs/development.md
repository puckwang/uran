# 開發環境

| 目的 | 指令 |
|---|---|
| 跑測試 | `podman compose --profile dev run --rm dev` |
| 啟動 relay (沒有 core) | `podman compose up --build miranda`，再以下列指令試呼叫 |

```sh
curl -s localhost:8090/mcp -H 'Content-Type: application/json' -H 'X-Uran-Agent: main' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'
```

| 測試 | 內容 |
|---|---|
| `src/` 單元測試 | JSON-RPC 與 tool 參數、行長度與 UTF-8、逾時、格式錯誤的 core 回覆 |
| `tests/server.rs` | 實際啟動 HTTP server：轉送內容、入口檢查的繞過案例 |

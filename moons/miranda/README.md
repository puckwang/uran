# Miranda

Uran System 的訊息轉送：agent 經 MCP 呼叫 Task List，miranda 轉給主機上的 uran core。

> 備註：名稱取自天王星的衛星 Miranda，即《暴風雨》中 Prospero 的女兒。

| 功能 | 說明 |
|---|---|
| agent 端 | MCP over HTTP (`POST /mcp`)，只在 internal 的 agent network |
| core 端 | core 以 `exec -i uran-miranda /miranda control` 接上，一行一個 JSON |
| 部署 | scratch image、非 root、唯讀根檔案系統、`cap_drop: ALL`，不連外 |

| 文件 | 內容 |
|---|---|
| [架構](docs/architecture.md) | 資料流、信任邊界 |
| [協定](docs/protocol.md) | MCP tool 與控制通道格式 |
| [開發](docs/development.md) | 編譯與測試 |

## 授權

[Apache-2.0](../../LICENSE)

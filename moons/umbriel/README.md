# Umbriel

Uran System 的 HTTPS 轉送：以 `https://<名稱>.localhost:1782` 開啟 agent 容器內的 dev server。

| 功能 | 說明 |
|---|---|
| 瀏覽器端 | TLS 1.3、HTTP/1.1、WebSocket |
| dev server 端 | 明文 HTTP/1.1，連線由 core 接進來 |
| core 端 | core 以 `exec -i uran-umbriel /umbriel control` 接上，一行一個 JSON |
| 部署 | scratch image、非 root、唯讀根檔案系統、`cap_drop: ALL`、`network_mode: none` |

使用方式見 [`uran forward`](../../docs/cli/agents.md#uran-forward)。

| 文件 | 內容 |
|---|---|
| [架構](docs/architecture.md) | 資料流、信任邊界 |
| [協定](docs/protocol.md) | 控制通道、改寫的 header、錯誤頁 |
| [開發](docs/development.md) | 編譯與測試 |

## 授權

[Apache-2.0](../../LICENSE)

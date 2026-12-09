# Titania

Uran System 的 WebUI 伺服器。使用者看到的行為見 [docs/web/README.md](../../docs/web/README.md)。

| 功能 | 說明 |
|---|---|
| 瀏覽器端 | `https://localhost:1781`：core daemon 監聽後以 `exec -i uran-titania /titania pipe` 轉送 |
| core 端 | core 以 `exec -i uran-titania /titania control` 接上，一行一個 JSON |
| 部署 | scratch image、非 root、`network_mode: none` |
| | 除記憶體中的密碼雜湊與 TLS 私鑰外，不持有秘密 |

| 目錄與文件 | 內容 |
|---|---|
| [規格](../../docs/web/README.md) | 行為、請求檢查、安全 header、權限 |
| [架構](docs/architecture.md) | 資料流、請求的處理順序、信任邊界 |
| [協定](docs/protocol.md) | 前端 API 的回應結構與控制通道 |
| [開發](docs/development.md) | 編譯與測試 |
| `proto/` | titania 與 core 共用的驗證規則與訊息 |
| `web/` | React + Vite 前端 |

## 授權

[Apache-2.0](../../LICENSE)

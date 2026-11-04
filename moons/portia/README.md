# Portia

Uran System 的套件 proxy **Portia**：代理 npm、NuGet、PyPI，以白名單過濾，並記錄每一個請求。

> 備註：名稱取自天王星 (Ouranos)，各服務以其衛星命名。

| 功能 | 說明 |
|---|---|
| 生態系 | npm、NuGet V3、PyPI Simple API，唯讀 |
| 過濾 | 套件名稱白名單，支援 `*`；`record` 只記錄，`enforce` 擋下 |
| 稽核 | JSON Lines，可同時輸出 stdout 與每日檔案 |
| 部署 | 靜態 binary＋scratch image |

## 快速開始

主機只需要 Podman 或 Docker：

```sh
podman compose up -d --build portia
npm install lodash --registry http://localhost:8080/npm/
podman compose logs portia
```

測試、冒煙測試與 enforce 模式試用見 [開發環境](docs/development.md)。

## 文件

| 文件 | 內容 |
|---|---|
| [開發環境](docs/development.md) | compose 服務、測試、試用 enforce 模式 |
| [架構](docs/architecture.md) | 請求流程、Adapter、網址改寫、安全設計 |
| [設定](docs/configuration.md) | TOML 欄位、白名單、客戶端設定 |
| [稽核紀錄](docs/audit-log.md) | 欄位、reason、查詢範例 |
| [部署](docs/deployment.md) | Containerfile、執行方式 |

## 授權

[Apache-2.0](../../LICENSE)

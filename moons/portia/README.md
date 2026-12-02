# Portia

[uran](../../README.md) 的套件 proxy：唯讀代理 npm、NuGet V3、PyPI Simple API，以套件名稱白名單過濾，每個請求都留下稽核紀錄。

## 快速開始

主機只需要 Podman 或 Docker：

```sh
podman compose up -d --build portia
npm install lodash --registry http://localhost:8080/npm/
podman compose logs portia
```

## 文件

| 文件 | 內容 |
|---|---|
| [開發環境](docs/development.md) | compose 服務、測試、試用 enforce 模式 |
| [架構](docs/architecture.md) | 範圍、請求流程、Adapter、網址改寫、安全設計 |
| [設定](docs/configuration.md) | TOML 欄位、白名單 (`*`、`record`／`enforce`)、客戶端設定 |
| [稽核紀錄](docs/audit-log.md) | 輸出 (JSON Lines，stdout 與每日檔案)、欄位、reason、查詢範例 |
| [部署](docs/deployment.md) | image (靜態 binary＋scratch)、執行方式、上線前檢查 |

## 授權

[Apache-2.0](../../LICENSE)

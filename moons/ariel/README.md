# Ariel

Uran System 的 egress proxy：agent 容器對外的唯一出口，以網域白名單過濾，deny-by-default。

| 功能 | 說明 |
|---|---|
| 過濾 | CONNECT 網域白名單，未設定時全部拒絕 |
| 稽核 | Squid access log，送到 stdout 與 TCP 稽核服務 |
| 部署 | Alpine＋Squid，非 root、唯讀 root filesystem、`cap_drop: ALL` |

## 快速開始

```sh
podman compose up -d --build egress
```

測試見[開發環境](docs/development.md)。

## 文件

| 文件 | 內容 |
|---|---|
| [架構](docs/architecture.md) | 請求流程、安全設計、已知限制 |
| [設定](docs/configuration.md) | 掛載點、稽核接收端、allowlist 格式、客戶端設定 |
| [稽核紀錄](docs/audit-log.md) | log 格式 |
| [開發環境](docs/development.md) | compose 服務、繞過測試 |

## 授權

[Apache-2.0](../../LICENSE)

# Ariel

Uran System 的 egress proxy **Ariel**：agent 容器對外的唯一出口，以網域白名單過濾，deny-by-default。

> 備註：名稱取自天王星的衛星 Ariel，即《暴風雨》中替 Prospero 傳遞訊息的精靈：所有對外傳遞都經過它。

| 功能 | 說明 |
|---|---|
| 過濾 | CONNECT 網域白名單，未設定時全部拒絕 |
| 稽核 | P0 為 Squid access log；P1 加入 TLS 攔截與 header、body 稽核 |
| 部署 | Alpine＋Squid，非 root、唯讀 root filesystem、`cap_drop: ALL` |

## 快速開始

```sh
podman compose up -d --build egress
podman compose --profile smoke run --rm smoke   # 繞過測試
```

## 文件

| 文件 | 內容 |
|---|---|
| [架構](docs/architecture.md) | 請求流程、安全設計、已知限制 |
| [設定](docs/configuration.md) | allowlist 格式、掛載點、客戶端設定 |
| [稽核紀錄](docs/audit-log.md) | log 格式 |
| [開發環境](docs/development.md) | compose 服務、繞過測試 |

## 授權

[Apache-2.0](../../LICENSE)

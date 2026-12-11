# 稽核紀錄

## Squid access log

一行一筆，格式為 Squid 預設的 `squid` logformat，同時輸出到：

| 目的地 | 用途 |
|---|---|
| 容器 stdout | 除錯、補查 |
| | 容器重建後消失 |
| `tcp://audit.invalid:5140` | 稽核服務長期保存與統計，例如 uran 的 Prospero |
| | 接收端需求與中斷時的行為見[設定](configuration.md#稽核接收端) |

| 欄位 | 說明 |
|---|---|
| 時間 | Unix 時間，單位秒，含毫秒 |
| 耗時 | 毫秒 |
| 來源 IP | agent 容器 |
| 結果／狀態碼 | 例如 `TCP_TUNNEL/200`，被擋時為 `TCP_DENIED/403` |
| bytes | 回給 client 的大小 |
| method | `CONNECT`、`GET` 等 |
| 目的地 | CONNECT 為 `host:port`，其他為網址 |
| 其餘 | 使用者、hierarchy／上游 IP、Content-Type |

```sh
podman compose logs egress | grep TCP_DENIED   # 被擋的請求
```

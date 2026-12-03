# 架構

miranda 只負責傳輸 (轉送、格式與大小檢查)，不保存任務狀態；core 再驗證每個請求、寫入 Task List 與稽核。系統層級的信任邊界見 [docs/architecture.md](../../../docs/architecture.md#信任邊界)。

```
agent (uran-agent 容器)
  └─ POST http://miranda:8080/mcp   (agent-net，internal)
       X-Uran-Agent: <session 名稱>
miranda (uran-miranda 容器)
  ├─ 入口檢查：Origin、content-type、agent 名稱、body 上限、JSON-RPC 與 tool 參數
  └─ unix socket /tmp/miranda/control.sock (容器內 tmpfs)
       ▲ exec -i uran-miranda /miranda control  (stdio)
uran core (主機)：驗證、Task List (SQLite)、稽核
```

## 信任邊界

| 項目 | 設計 |
|---|---|
| miranda 被攻破 | 只能偽造或丟棄訊息；狀態改變仍要通過 core 的驗證 |
| 控制 socket | 容器內 tmpfs (0700 目錄、0600 socket)，不共用給任何容器 |
| 一條控制連線 | 已有連線時新的連線直接關閉 (其他程序搶不走 core 的通道)；中斷時等待中的請求立即失敗 |

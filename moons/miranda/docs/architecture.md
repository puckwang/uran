# 架構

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

| 元件 | 角色 |
|---|---|
| miranda | 傳輸：轉送、格式與大小檢查；不保存任務狀態 |
| uran core | 管控：再次驗證每個請求、寫入 Task List 與稽核 |

## 信任邊界

| 項目 | 設計 |
|---|---|
| agent 連得到 miranda | miranda 只做格式檢查，不持有秘密；被攻破也只能偽造或丟棄訊息，所有狀態改變仍要通過 core 的驗證 |
| 控制 socket | 只在 miranda 容器內的 tmpfs (0700 目錄、0600 socket)，沒有共用給任何容器；core 經容器引擎的 `exec` 連入，不經網路 |
| agent 身分 | `X-Uran-Agent` header 由 `uran agent` 依 session 名稱設定；v0 沒有 ACL，agent 可以偽造其他名稱 (只用於分辨與稽核) |
| 對外連線 | 無；只在 internal network |
| 一條控制連線 | 已有連線時，新的連線直接關閉 (其他程序搶不走 core 的通道)；連線中斷時等待中的請求立即失敗 |

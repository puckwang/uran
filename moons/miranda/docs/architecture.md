# 架構

miranda 只負責傳輸：轉送、格式與大小檢查，不保存任務狀態與用量。core 再驗證每個請求，寫入 Task List 與稽核。系統層級的信任邊界見 [docs/security.md](../../../docs/security.md#信任邊界)。

```
agent (每個 Environment 的 agent 容器)
  └─ POST http://miranda:8080/mcp、/hook、/hook/quota、/hook/mask、/hook/scan、/hook/results   (agents，internal)
       X-Uran-Agent: <agent 名稱>
       X-Uran-Session: <session id>
miranda (uran-miranda 容器)
  ├─ 入口檢查：Origin、content-type、agent 名稱、session id、body 上限、JSON-RPC 與 tool 參數、hook 的 schema
  └─ unix socket /tmp/miranda/control.sock (容器內 tmpfs)
       ▲ exec -i uran-miranda /miranda control  (stdio)
uran core (主機)：驗證、Task List (SQLite)、稽核
```

## 信任邊界

- **miranda 被攻破**：只能偽造或丟棄訊息
    - 狀態改變仍要通過 core 的驗證
- **控制 socket**：容器內 tmpfs，不共用給任何容器
    - 目錄 0700、socket 0600
- **一條控制連線**：已有連線時，新的連線直接關閉，其他程序搶不走 core 的通道
    - 中斷時，等待中的請求立即失敗
    - core 停止讀取時，請求照樣在期限內逾時
- **資源上限**：每個來源 IP 512 條連線、全部 2048 條，超過時直接關閉；容器的 fd 上限 4096、記憶體上限 1 GB (`runtime/compose.yml`)
    - 期限：送出請求 (含 body) 60 秒、閒置 300 秒、不讀回應 120 秒；等待核准中的請求不受限
- **停止**：SIGTERM 後最多等進行中的請求 5 秒

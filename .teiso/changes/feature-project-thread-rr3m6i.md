# feature/project-thread-rr3m6i

## 已確定的決定
- [x] 每個設定在 Web 都看得到目前的值；高風險的不能在 Web 改，顯示怎麼執行 (Puck 2026-12-29)
- [x] 只開放 HTTPS 轉送的 port (`web.dev_port`) 在 Web 改；Ubuntu 套件、WebUI 與主機連線只顯示值和指令 (Puck 2026-12-29)

## 實作規格
- 「怎麼改」是共用元件，指令範本集中一處；測試擋下不能在 Web 改卻沒寫指令的設定
- 指令帶目前的值，不用 `<…>`：貼上時 shell 會當成重新導向
- 新的唯讀 op `access.get` 回傳主機連線、憑證到期日與資料目錄，不含私鑰與密碼；加入的主機也能讀

## 自行決定的細項
- Agent 仍不能以 `propose_setting` 提出 `web.dev_port`
- 收回主機的權限也不放 Web：誤按會斷線，要到那台的終端機才能恢復
- 只用在 MR 或 Issue 的清單可以在 Web 設成沒有人 (收緊)
- 「系統 → 其他主機」只留狀態與缺的 Secret，加入與移除移到「設定 → 主機連線」
- 修正 `uran config set web.dev_port` 一律失敗：值沒有轉成數字
- 採事前審查

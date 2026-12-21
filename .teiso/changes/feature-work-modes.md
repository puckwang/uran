# feature/work-modes

## 已確定的決定
- [x] 三種工作模式：對話 (固定開)、指揮、任務佇列；每個 Agent 各自開關，介面只顯示有 Agent 開著的模式 (Puck 2026-12-21)
- [x] 每段 Thread 都有一個任務 (MR、Issue、自訂)：`spawn_thread` 依 `target` 建立並由 Thread claim，沿用任務的權限與範圍；任務頁為所有工作項目的總覽 (Puck 2026-12-21「coordinator 會給 Thread 做的事」)
- [x] Thread 封存時或 Agent `complete_task` 時結束任務；結束的任務 (done、failed、cancelled) 可重新開啟 (Propose 第 1 題)
- [x] 自動接單直接以任務回合執行，不經主對話；觸發者 (`gitlab.triggers`) 與信任的使用者 (`trusted_users`，內容只當參考) 拆開 (第 2 題)
- [x] Thread 層數：每個 Agent 設最多幾層，預設 1、上限 3；整棵樹同時進行中最多 8 段 (第 3 題)
- [x] 指揮其他 Agent：不行 (預設)、勾選的、全部；自己的 Thread 一律可以 (第 4 題；Puck「Agent 也可以自己開自己的 Thread」)
- [x] 直接遷移，不保留舊行為 (測試版)：coordinates 有值者開指揮且範圍為勾選；supervises 刪除；任務佇列全關、triggers 空 (第 5 題)
- [x] 沒有 Agent 開任務佇列時停止輪詢 To-Do，GitLab tool 照常 (第 6 題)
- [x] `spawn_thread` 可指定 model、effort，省略用 Thread Agent 的設定；全部可用不設上限 (第 7 題)
- [x] 進度清單用 Claude Code 的 TaskCreate／TaskUpdate；移除 uran 的 MCP `todo`、待辦分頁、`uran todo` (第 8 題)
- [x] Claude 訂閱的觸發者限制只算 triggers (第 9 題)
- [x] 拿掉 Supervisor (Puck 2026-12-21)
- [x] 沒有任何 Agent 時自動建立 `default` Agent，可改名、刪除 (Puck 2026-12-21)
- [x] 頂列右側放總覽的五個狀態 (等待、處理中、待核准、完成、失敗)，待核准取代核准按鈕 (Puck 2026-12-21)
- [x] 採事後審查；今晚實作，push 與併入 PR 49 前先問 (Puck 2026-12-21「我認為處理得完」)

## 自行決定

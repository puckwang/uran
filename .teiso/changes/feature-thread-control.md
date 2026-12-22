# feature/thread-control

## 已確定的決定
- [x] 設計取捨由委員會決定，偏向開放；以通知或可調的設定取代直接禁用，因為每個人的使用情境不同 (Puck 2026-12-22)

以下由委員會決定，待 Puck 追認：

- [x] 代核准的範圍太少，Bash 等也要能核准，並逐項勾選 (Puck 2026-12-22)。主對話推定的預設：除了 force push、套件、改 Claude 設定以外全開，待 Puck 追認
- [ ] `approves` 可列 Thread 提出的全部請求；push 依原因拆成 6 項，MR 的 approve 獨立一項 (3:0)
- [ ] 權限詢問可代答，依 tool 分 6 項；只允許那一次 (3:0)
- [ ] 代核准的模型、等待 (0–300 秒)、每回合筆數每個 Agent 可設，預設 Opus、30 秒、5 筆；設為 0 秒時另外確認 (3:0)
- [ ] 中間層代核准可設，預設關；範圍取整條上層的交集，條件取最嚴的 (3:0)
- [ ] Thread 數量每個 Agent 可設，以最上層主對話的 Agent 為準；調低只擋新的 (3:0)
- [ ] 執行歷程給步驟清單與單一步驟的完整內容，只能讀自己的下層，讀取寫稽核 (3:0)
- [ ] Thread 互傳訊息預設關 (2:1；少數意見為預設開)
- [ ] `list_agents` 不列 WebUI 對話的 session id (3:0)

## 實作規格
- 設定在 `agents.<名稱>.conduct` (`uran_web_proto::agents::Conduct`，省略的欄位為預設)；上限由 `Store::conduct` 沿 `parent` 找到最上層的 Agent
- 代核准的權限由 `threads::authority` 沿整條上層計算；排程在 daemon 記憶體 (`SCHEDULED`)，到期時重新檢查
- 權限詢問以 `request_id` 與輸入的 hash 綁定，生效時比對，換了輸入就不核准
- 訊息存 `tasks.db` 的 `chat_peers` (遷移 `2026122204_chat_peers`)

## agent 自行決定的細項
- 互傳訊息的配額：每段 Thread 每小時送出 30 則、累積 50 則未讀；滿了拒絕新的，不丟舊的
- 為訊息開的回合計入收到的 Thread 自己的 `wakes_per_hour`，與它當主對話的喚醒分開計算
- 訊息只叫醒閒置的 Thread；待審查、失敗的只累積，避免蓋掉等你看的結果
- `conduct` 只能在 WebUI 修改 (同 `approves`)
- WebUI 的整數欄位離開時才檢查，超出範圍時還原並說明 (同總覽的設定欄位，共用 `IntField`)

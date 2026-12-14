# feature/coordinator

## 已確定的決定
- [x] Thread 回合結束時自動喚醒主對話，每段主對話每小時最多 12 次，回合進行中的通知併到下一回合 (回覆 Propose 第 1 題，採建議)
- [x] 新設定 `agents.<名稱>.coordinates` 限定可指揮的 Agent，比照 `supervises`，修改屬放寬操作 (回覆 Propose 第 2 題，採建議)
- [x] ~~封存即現有的 `closed`，不能重新開啟 (回覆 Propose 第 3 題，採建議)~~：2026-12-13 改為下一條
- [x] 自 `master` 開 `feature/coordinator`，不依賴 `feature/gitlab` (回覆 Propose 第 4 題，採建議)
- [x] 進文件與實作前，先做「指揮」頁的畫面 prototype 給 Puck 看 (對話，2026-12-12)
- [x] 不另開「指揮」頁：Thread 面板併入對話頁，開啟主對話或它的 Thread 時顯示在右側 (對話，2026-12-12)
- [x] Thread 在對話清單縮排收在主對話底下 (回覆，2026-12-12)
- [x] 對話清單中開過兩段以上 Thread 的對話，頭像與一般對話不同 (對話，2026-12-12)
- [x] 對話「結束」改為「封存」：封存仍是 `closed`，可以查看，也可以取消封存回到 `idle` (Puck 2026-12-13：「對話應該已封存而非結束對話？」)
- [x] 參考 Claude Projects (Duet) 的 Overview 改善介面，由 agent 主導，Puck 事後看成果 (Puck 2026-12-13)
- [x] 採事後審查：文件與 code 一起完成，合併前由 Puck 審查 (回覆，2026-12-12：「可開始指揮實作」)

## 實作規格
- Thread 是有 `parent` 的對話；狀態新增 `review` (回合中 `report(review_ready)` 且正常結束)
- 通知存在 `chat_wakes`；daemon 每秒的 tick 開始排入的 Thread 回合，主對話閒置、本小時喚醒未滿 12 次時開喚醒回合
- 呼叫者以 `X-Uran-Session` 對到執行中的 WebUI 回合，來源 IP 要等於 Environment 的 IP

## agent 自行決定的細項
- 上限：未結束 Thread 20、回合進行中 4、累積通知 50 (丟最舊)、`report` 摘要 4000 字元、`read_thread` 最後 20 段 × 4000 字元
- `report` 摘要的控制與看不見的字元換成空白；使用者送出時附上的通知不計入每小時的喚醒
- `threads::op` 的呼叫來源包成 `Origin`；喚醒條件抽成 `due()` 以便不啟動容器即可測試
- 前端以 `/api/chats/threads` 取 Thread 面板，清單的頭像與 Thread 數用 `ChatView.threads`
- 取消封存：`chats.reopen`，Agent 要還在設定中；未封存的 WebUI 對話 200 段、主對話未封存的 Thread 20 段時拒絕；主對話的 Thread 不跟著取消封存
- 參考 Projects 的 Overview：Thread 面板分組改為「等你處理」(等你回答＋失敗)、待審查、執行中、閒置、已封存；面板可收起，收起時按鈕有點提示；主對話中 `spawn_thread` 的結果下方有 Thread 連結

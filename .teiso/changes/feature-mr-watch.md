# feature/mr-watch

## 已確定的決定
- [x] MR 有變動時喚醒主對話，取代固定間隔的重複喚醒 (Puck 2026-12-23，Propose 第 1 題)
- [x] 任何人的 MR 動作都可以喚醒 (Puck 2026-12-23，第 2 題)
- [x] 每段對話每天最多 40 次，可設定；另受每小時 12 次的限制 (Puck 2026-12-23，第 3 題)

## agent 自行決定的細項
- daemon 每 2 分鐘查一次，與 GitLab 頁的新動態同一個間隔；不用 webhook
- 擴充 `schedule` tool (`action: watch`)，不新增 tool；啟用沿用 `permissions.schedule`
- 每日上限以滾動的 24 小時計算；到達時變動留著合併，不丟棄
- 提示只含編號、種類、數量與 commit，不含 GitLab 上的文字
- 每段對話 5 個、全部 30 個、指定的 MR 最多 20 個；審查者的清單讀最新 200 個
- uran 自己推的 commit 以 `push` 成功時記下的 HEAD 判斷，不看 commit 的作者 (可偽造)

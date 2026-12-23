# feature/mr-replies

## 已確定的決定
- [x] 需求 2 (每 5 分鐘重複喚醒) 不做，由 MR 事件喚醒取代 (Puck 2026-12-23，Propose 第 1 題)
- [x] 任何人的 MR 動作都可以喚醒；每段對話每天最多 40 次，可設定 (Puck 2026-12-23，第 2、3 題；另一個 PR 實作)
- [x] 放寬：不受信任的 Thread 的 `report` 標明後給主對話，文字、步驟、代核准照舊排除 (Puck 2026-12-23，第 4 題)
- [x] 留言設為 internal 時不能回在公開的討論串，回錯誤並說明 (Puck 2026-12-23，第 5 題)

## agent 自行決定的細項
- 要核准的回覆先以 oberon 的 `comment_check` 檢查，送不出去的不請使用者核准
- `gitlab.mr.reviewed_note` 預設 `true`；和 `comment_draft` 一起用時 `reviewed` 不呼叫 GitLab，避免送出使用者的 draft

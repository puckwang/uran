# feature/project-thread-kaf9gj

Agent 可以合併範圍內的 MR。

## 已確定的決定
- [x] Agent 能提出合併，每次經使用者核准；核准卡片列出分支、commit、pipeline 結果、未解決的討論與核准數，有新的 push 就要重新核准 (Puck 2026-12-30，決定卡「可以，每次經我核准」)
- [x] 功能都要可以開關、可以設定 (Puck 2026-12-30)：允許、詢問、拒絕，預設詢問；主對話代核准另外勾選，預設不行 (coordinator 的解讀)
- [x] 事後審查：文件與 code 一起完成，push 前先問 Puck

## 實作規格
- `merge_mr` 不需 claim：core 向 oberon 查現況 (`merge_check`) → 依 `gitlab.approval.merge` 核准 → `merge`
- 核准後重送時再查一次，commit、目標分支或 squash 不同就和核准的不符
- oberon 的合併與 WebUI 的 Merge 共用同一段程式

## 自行決定的細項
- `sha` 必填：設成允許時，也只能合併 Agent 看過的 commit
- GitLab 不能合併時直接回原因，不請使用者核准
- 分支或標題太長、含看不見的字元，卡片放不下時拒絕
- GitHub 的 PR 不支援：GitHub connector 還不能讀 PR 的檢查與審查結果

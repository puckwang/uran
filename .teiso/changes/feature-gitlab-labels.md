# feature/gitlab-labels

Agent 可以幫 MR、Issue 加或移除 label。

## 已確定的決定
- [x] 支援幫 Issue 與 MR 加 label (Puck 2026-12-24：「支援加上 issue or mr label」)
- [x] 事後審查：文件與 code 一起完成，push 前先問 Puck

## 實作規格
- `label_on` 不需 claim，流程同 `comment_on`：檢查參數與開關 → 向 oberon 查對象 (範圍、機密 Issue) → 依 `gitlab.label_any` 核准 → `set_labels`
- oberon 再檢查一次開關、範圍與 label 是否存在，並比對 GitLab 回應的 label

## 自行決定的細項
- MR 與 Issue 共用一個 tool 與一個設定，不擴充 `mr_update`：對話中沒有 claim 的任務時也要能用
- `gitlab.label_any` 預設 `ask`；`mr_update`、`issue_update` 為拒絕時那一類不能改，升級後不會繞過原本較嚴的設定
- 既有的 `issue_update` 不變
- `gitlab_list` 加 `kind: labels`：只能加既有的 label，agent 要先查得到

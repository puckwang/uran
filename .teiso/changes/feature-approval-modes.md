# feature/approval-modes

## 已確定的決定
- [x] deny 規則依風險分級：讀秘密、改 credential 與 remote、外送類預設維持 deny (可改詢問或通知)；其他預設通知 (Puck 2026-12-17，Propose 第 1 題)
- [x] 編輯 `CLAUDE.md`、`.claude/` 預設詢問，可暫時 (1 小時、這段對話) 或永久允許 (Puck 2026-12-17，第 2 題，採建議)
- [x] 上層 Agent 只有主對話，`supervises` 不給核准權 (Puck 2026-12-17，第 3 題，採建議)
- [x] `approves` 預設含低風險：留言、push 自己的分支、開 MR、start background；固定排除清單照舊 (Puck 2026-12-17，第 4 題)
- [x] 上層核准留 30 秒：先通知，30 秒內可取消 (Puck 2026-12-17，第 5 題)
- [x] 只有 Opus 能自動核准，其他模型退回由人核准 (Puck 2026-12-17)
- [x] 採事後審查：直接實作，push 或開 PR 前先問 Puck (Puck 2026-12-17：「開始執行吧」)

## 實作規格
- 權限模式表在 `core/src/permits.rs`；規則的風險分類寫死 (關鍵字)，測試列出預設放寬的規則清單
- 核准參數存 `approvals.args` (≤ 64 KiB)，miranda `approval_args` 取回後走一般參數檢查
- 代核准排程在 daemon 記憶體 (`threads::SCHEDULED`)，每秒的 tick 到期才核准；重啟後消失 (fail closed)
- 暫時允許在 daemon 記憶體 (`chat::GRANTS`)；永久允許寫 `permissions.rules`

## agent 自行決定的細項
- `start background` 不在 `approves`：背景執行是權限詢問，不是核准；預設已是通知，設為詢問時由你回答
- `push` 的代核准只限只因 CI 檔要核准的 push (detail 沒有 replaces、foreign)
- 動作的模式只開 `package`、`forward`、`transfer`；GitLab 操作沿用 `gitlab.*` 的 allow/ask/deny
- 在主機上會執行的 workspace 檔案 (`.git/hooks`、`.vscode`、`.envrc`、`.husky`、`.pre-commit-config.yaml`、`.mcp.json`) 歸為高風險 (code-review：workspace 在主機上)
- 代核准到期時依當下設定重新檢查；每回合上限以回合 (session) 計，不因到期而重算
- 通知保留最近 500 則；WebUI 核准頁顯示最近 100 則中的 8 則 (可展開)

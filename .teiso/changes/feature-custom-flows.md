# feature/custom-flows

## 已確定的決定
- [ ] 流程由 uran 自己定義與執行，不用 Claude Workflow (決定卡 2026-12-24)
- [ ] 主畫面是畫布 (決定卡 2026-12-24)；清單、對話、文字與時間軸之後放在其他 tab (專案聊天 2026-12-24)
- [ ] 這個分支先做引擎與畫布 (專案聊天 2026-12-24「更正，先做畫布」)
- [ ] Agent 改流程：步驟自由改，放寬要核准；存起來的流程沒有放寬就直接存並通知 (決定卡 2026-12-24)。之後的分支實作

## 實作規格
- 流程的型別與檢查在 `moons/titania/proto/src/flows.rs` (core、titania 共用)；引擎的規則是 `core/src/flows.rs` 的純函式，daemon 端在 `core/src/commands/flows.rs`
- 資料表：`flows` (定義與 `rev`)、`flow_runs` (整份狀態的 JSON)、`flow_chats` (對話屬於哪次執行)；每次改狀態在一個 `IMMEDIATE` 交易內讀、改、寫
- 每秒一次：先結算回合已結束的 Agent，再走下一步，再開始排入的回合 (與排程同一個迴圈)
- 開始回合：先記下對話 id，`chat::begin` 成功後才清掉待辦；中途當機時重做，不會漏做

## 自行決定的細項
- 步驟的對話來源是 `flow`，不是 Thread：Thread 的通知會喚醒主對話，流程不需要主對話；也不佔 200 段未封存對話的上限
- 畫布以 SVG 與 HTML 自己畫，沒有新套件
- 同一次流程共用 GitLab 任務 (Propose 提到) 這個分支先不做：步驟以 `clone`、`push` 照一般對話的規則

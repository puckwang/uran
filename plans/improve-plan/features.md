# 功能提案：第一批 (剩 18 項，1～20)

基準：`master` (ad798d7)。只列目前程式與 `docs/` 都還沒有的功能。介面類附 mockup：以 mock e2e server 的 WebUI 為底，換掉頁面內容後截圖，右下角標 `MOCKUP`。

2026-12-10 對照 `feature/quirky-lovelace-fcndl0` (4a6c2fd) 移除已實作的 2 項：6 (Auto 的每次執行成為可接續、可在 WebUI 查看的對話)、18 (`gitlab.mr.comment_draft`)。

## 總表

| # | 分類 | 功能 | 價值 | 工作量 | 畫面 |
|---|---|---|---|---|---|
| 1 | 介面 | 任務清單的伺服器端分頁、篩選與排序 | 高 | 中 | [f01](images/f01-task-filters.png) |
| 2 | 介面 | Environment 的啟動、停止、重啟 | 高 | 小 | [f02](images/f02-env-controls.png) |
| 3 | 介面 | 系統頁的服務狀態、單一服務重啟與 log | 中 | 中 | [f03](images/f03-system-services.png) |
| 4 | 介面 | 核准卡片的彩色 diff、依檔案展開、拒絕原因 | 高 | 中 | [f04](images/f04-approval-diff.png) |
| 5 | 介面 | 手機版：抽屜導覽、底部分頁、大按鈕核准 | 中 | 中 | [f05](images/f05-mobile.png) |
| 7 | 介面 | 結構化的 Tool 權限編輯器 | 中 | 中 | [f07](images/f07-permission-editor.png) |
| 8 | 介面 | 稽核摘要的趨勢、下鑽與匯出 | 中 | 中 | [f08](images/f08-audit-drilldown.png) |
| 9 | 介面 | 全域搜尋與指令面板 (⌘K) | 中 | 中 | [f09](images/f09-command-palette.png) |
| 10 | 介面 | Auto 規則測試與重播 | 高 | 小 | [f10](images/f10-auto-rule-tester.png) |
| 11 | 介面 | Review 進度 (checklist) 視覺化 | 中 | 小 | [f11](images/f11-review-progress.png) |
| 12 | 功能 | `uran forward --env` (CLI 與 WebUI 對等) | 中 | 小 | — |
| 13 | 功能 | 任務優先度與相依 | 中 | 中 | — |
| 14 | 功能 | 每個 Agent 的 token 預算，超過時停 Auto | 高 | 中 | — |
| 15 | 功能 | 卡住的 session 偵測 (無進度自動處理) | 高 | 中 | — |
| 16 | Agent Coding | 專案的建置／測試配方與 `run_checks` tool | 高 | 中 | — |
| 17 | Agent Coding | 任務範本與驗收條件 | 中 | 小 | — |
| 19 | Agent Review | 增量 review (自動記錄上次 review 的版本) | 高 | 中 | — |
| 20 | Agent Review | 跨任務的 MR review 記憶 | 中 | 中 | — |

建議先做：2、10、14、15、16、19 (小工作量或直接降低 token 浪費與失敗率)。

## 介面

### 1. 任務清單的伺服器端分頁、篩選與排序

| 項目 | 內容 |
|---|---|
| 現況 | core 回傳最新 200 筆，篩選只在這 200 筆內 (見 bug 2)；只能依標題與狀態篩選 |
| 提案 | `tasks.list` 加 `agent`、`source`、`project`、`since`、`sort`、`offset`、`limit`，在 SQLite 篩選；筆數回傳「符合 / 全部」；篩選寫進 URL，可分享 |
| 相關 | 修掉 bug 2 的同時完成 |

![f01](images/f01-task-filters.png)

### 2. Environment 的啟動、停止、重啟

| 項目 | 內容 |
|---|---|
| 現況 | 只能用 CLI (`uran start`、`uran stop`) 或等閒置停止；設定變更後要「套用」才重建 |
| 提案 | Environment 清單每列有啟動、停止、重啟；停止前的確認框列出會中斷的 session 與轉送 (facts)；誘餌鎖住的列直接顯示「查看稽核」「確認並解鎖」 |

![f02](images/f02-env-controls.png)

### 3. 系統頁的服務狀態、單一服務重啟與 log

| 項目 | 內容 |
|---|---|
| 現況 | 系統頁已有每個容器的狀態、CPU、RAM 與 log；但不能重啟單一服務，看不到 healthcheck 結果、執行時間與重啟次數，log 不能只看錯誤或下載 |
| 提案 | 加上 health、執行時間、重啟次數欄；單一服務重啟 (確認框、寫稽核)；log 面板可只看錯誤、下載、跳到稽核 |

![f03](images/f03-system-services.png)

### 4. 核准卡片的彩色 diff、依檔案展開、拒絕原因

| 項目 | 內容 |
|---|---|
| 現況 | 摘要只顯示前 5 行純文字 (見下圖)；拒絕時無法告訴 agent 原因 |
| 提案 | 依檔案摺疊的彩色 diff，CI 設定預設展開並排第一；統計 (commits、檔案數、+/−)；鍵盤操作 (`j`/`k`、`a`、`r`)；拒絕可附原因，作為 tool 的錯誤訊息回給 agent |

| 現況 | 提案 |
|---|---|
| ![現況](images/now-approvals.png) | ![f04](images/f04-approval-diff.png) |

### 5. 手機版

| 項目 | 內容 |
|---|---|
| 現況 | 390px 寬時導覽佔一半畫面，表格被截斷，無法核准 (見 bug 39) |
| 提案 | 窄螢幕時導覽改為抽屜，底部固定 4 個分頁 (總覽、核准、任務、Agent)；核准卡片的按鈕加大、固定在卡片底部 |

| 現況 | 提案 |
|---|---|
| ![現況](images/b39-mobile-now.png) | ![f05](images/f05-mobile.png) |

### 7. 結構化的 Tool 權限編輯器

| 項目 | 內容 |
|---|---|
| 現況 | Agent 的 Tool 權限是 JSON 文字框；Auto 中沒人能回答 `ask`，等於 deny，畫面上沒有提示 |
| 提案 | 規則表 (類型、規則、來源)，managed 的規則唯讀；新增時選 Tool 再填參數；Auto 開啟時標出 `ask` 的規則；「測試」輸入一個 tool 呼叫，顯示哪條規則生效 |

![f07](images/f07-permission-editor.png)

### 8. 稽核摘要的趨勢、下鑽與匯出

| 項目 | 內容 |
|---|---|
| 現況 | 摘要是大數字卡片，不能點、沒有趨勢、不能匯出 |
| 提案 | 每張卡片與上一期比較；每日長條圖，點長條下鑽到依規則、Agent 的明細，再點進對應的稽核分頁 (帶入篩選)；匯出 CSV、JSON (經過同樣的遮蔽) |

![f08](images/f08-audit-drilldown.png)

### 9. 全域搜尋與指令面板 (⌘K)

| 項目 | 內容 |
|---|---|
| 提案 | ⌘K (或 `/`) 開啟：搜尋 Agent、任務 (id、標題、MR)、Environment、設定頁；常用操作 (開關 Auto、重啟 Environment) 也在這裡，危險操作仍走確認框 |

![f09](images/f09-command-palette.png)

### 10. Auto 規則測試與重播

| 項目 | 內容 |
|---|---|
| 現況 | 任務沒人接或交給錯的 Agent 時，只能從 Auto 歷程的英文原因推測 |
| 提案 | 輸入假設的任務 (類型、專案、建立者、label，或貼 MR 網址)，依分派順序列出每個 Agent 的規則是否符合與原因；「用最近 50 個任務重播」：改規則前先看哪些任務會改由誰處理 |
| 實作 | 共用 `target_agent`、`may_take`，不另寫一份規則判斷 |

![f10](images/f10-auto-rule-tester.png)

### 11. Review 進度 (checklist) 視覺化

| 項目 | 內容 |
|---|---|
| 現況 | 總覽只提示「1 份 review checklist 還有未標記的項目」 |
| 提案 | 每份 checklist 的進度條 (reviewed、issue、未標)，依檔案列出；點未開始的檔案看 hunk；supervisor 或使用者可直接送建議 (例：先看 migration) |
| 前提 | 先修 bug 45 (44 已修)，否則進度不準 |

![f11](images/f11-review-progress.png)

## 功能

| # | 功能 | 現況 | 提案 |
|---|---|---|---|
| 12 | `uran forward --env` | `uran forward` 只轉送 default Environment，其他 Environment 只能用 WebUI 轉送 | 加 `--env <名稱>`，與 WebUI 共用 `forward_start` 的檢查與稽核；`uran forward --list` 列出所有 Environment 的轉送 |
| 13 | 任務優先度與相依 | 一律 FIFO (`ORDER BY id`)；無法表達「B 等 A 完成」 | `priority` (高、一般、低) 與 `after <id>`；Auto 依優先度挑任務，相依未完成的顯示等待原因；agent 的 `create_task` 可帶相依 |
| 14 | 每個 Agent 的 token 預算 | usage 只做統計；Auto 失控時只能等 `task_minutes` | 每日、每任務的 token 上限 (設定檔與 WebUI)；超過時停止這個 Agent 的 Auto、執行中的 session 收尾，並進「待處理」；以 hook 回報的 usage 計算 (agent 可偽造，只當保險絲) |
| 15 | 卡住的 session 偵測 | 「卡住」只指 claim 中卻沒有 session 的任務；session 還活著但沒有進度 (等待輸入、重複失敗) 時只能等 `task_minutes` 逾時 | N 分鐘內沒有任何 tool 呼叫或 token、同一個 tool 以相同參數連續失敗 M 次時，判定卡住；依設定提醒、送 guidance 或結束 session 並重新排入 |

## Agent Coding

| # | 功能 | 現況 | 提案 |
|---|---|---|---|
| 16 | 建置／測試配方與 `run_checks` | agent 每次都要自己摸索怎麼建置與測試，常跑錯指令或跑太久 | 專案層級的配方 (`setup`、`lint`、`test`、`timeout`，由使用者核准後存在 core，不讀 repo 內的檔案)；MCP tool `run_checks` 依配方執行並回傳摘要 (失敗的測試名稱、前 N 行錯誤)；結果寫進任務的執行紀錄 (功能 6) |
| 17 | 任務範本與驗收條件 | 手動建立任務只有標題與內容 | 範本 (例：修 bug、升級套件、補測試) 帶預設的內容與驗收條件 (checkbox)；agent 以 `complete_task` 回報每一條的結果，未全部通過時任務標「需要人確認」 |

## Agent Review

| # | 功能 | 現況 | 提案 |
|---|---|---|---|
| 19 | 增量 review | 已有 `mr_versions` (兩次 push 之間的 diff) 與 `read_threads`，但沒有記錄上次 review 到哪個版本，agent 要自己比對；`checklist_gen` 只能對 base 產生，無法只列新的變更 | `review reviewed` 時記下 MR 的 version id；下一輪 checkout 的 `CONTEXT.md` 標出「上次 review 的版本」；`checklist_gen` 可指定 `since_version`，只列之後新增的 hunk，舊留言所在的行有變更時標出 |
| 20 | 跨任務的 MR review 記憶 | 每個 review 任務從零開始，同一個 MR 第二輪不知道上一輪說過什麼 | 每個 MR 一份 review 記錄 (已提出的問題、作者的回覆、已解決的項目)，只存 core 的 Task List；下一輪 checkout 時放進 `CONTEXT.md` 的 trusted 區段 (只含 agent 自己寫的摘要與狀態，不含 MR 內的文字) |

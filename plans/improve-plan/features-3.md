# 功能提案：第三批 (20 項，41～60)

基準：`feature/quirky-lovelace-fcndl0` (4a6c2fd)。只列目前程式、`docs/` (含 `roadmap.md`) 與 [第一批](features.md)、[第二批](features-2.md) 都還沒有的功能；多數針對這個分支新增的 WebUI 對話、`propose_reply`、draft note 與私有 registry。介面類附 mockup：以 mock e2e server 的 WebUI 為底，換掉頁面內容後截圖，右下角標 `MOCKUP`。

都不需要新套件或新的外部端點。

## 總表

| # | 分類 | 功能 | 價值 | 工作量 | 畫面 |
|---|---|---|---|---|---|
| 41 | 介面 | 權限詢問的「一律允許」直接寫入 Tool 權限 | 高 | 小 | [f41](images/f41-chat-always-allow.png) |
| 42 | 介面 | 跨對話全文搜尋 | 中 | 中 | [f42](images/f42-chat-search.png) |
| 43 | 介面 | 私有 registry 連線測試 | 中 | 小 | [f43](images/f43-registry-test.png) |
| 44 | 介面 | 設定遷移的差異預覽與還原 | 中 | 小 | [f44](images/f44-migration-diff.png) |
| 45 | 介面 | Tool 權限模擬器 | 中 | 中 | [f45](images/f45-permission-sim.png) |
| 46 | 介面 | 對話每回合的用量、花費與每日上限 | 高 | 中 | [f46](images/f46-chat-usage.png) |
| 47 | 功能 | 對話匯出 (Markdown、JSON) | 中 | 小 | — |
| 48 | 功能 | 對話轉成任務交給 Auto | 高 | 中 | — |
| 49 | 功能 | 並行 tool 的權限詢問排隊 | 中 | 中 | — |
| 50 | 功能 | 對話分支 (fork) | 中 | 中 | — |
| 51 | 功能 | WebUI 登記 repo、請 agent clone | 中 | 小 | — |
| 52 | 功能 | 檔案編輯器儲存前 diff 與衝突合併 | 中 | 中 | — |
| 53 | 功能 | draft note 送出前編輯 | 高 | 小 | — |
| 54 | Agent Coding | 對話附加截圖與檔案 | 高 | 中 | — |
| 55 | Agent Coding | 提示範本 | 中 | 小 | — |
| 56 | Agent Coding | 對話中引用任務、MR、Issue (`#123`、`!34`) | 中 | 小 | — |
| 57 | Agent Coding | 回合結束的變更摘要與 commit 建議 | 中 | 中 | — |
| 58 | Agent Review | `propose_reply` 的批次核准與回覆範本 | 中 | 小 | — |
| 59 | Agent Review | review 留言的嚴重度標記 (blocking、nit) 與過濾 | 高 | 中 | — |
| 60 | Agent Review | draft 預覽對照 MR diff 的行 | 高 | 中 | — |

## 介面

### 41. 權限詢問的「一律允許」直接寫入 Tool 權限

| 項目 | 內容 |
|---|---|
| 現況 | 對話的權限詢問只有允許、拒絕；ⓘ 寫「要一律允許時修改 Agent 的 Tool 權限」，使用者得離開對話、自己寫規則 (常寫得太寬，例如 `Bash(*)`) |
| 提案 | 第三個按鈕「一律允許」：由這次的 tool 與命令前綴產生規則 (例 `Bash(npm test:*)`)，可先改窄再寫入該 Agent 的 allow；不產生 `Bash(*)` 與含 `;`、`&&`、`\|` 的規則；managed-settings 的 deny 仍優先；寫稽核 (放寬) |

![f41](images/f41-chat-always-allow.png)

### 42. 跨對話全文搜尋

| 項目 | 內容 |
|---|---|
| 現況 | 對話清單只有「未結束／全部」，找某次討論或某個錯誤訊息只能逐段打開 |
| 提案 | 以 SQLite FTS5 (rusqlite bundled 已含) 索引使用者訊息與 agent 回覆 (不含 tool 輸出，事件已遮蔽秘密)；可依 agent、期間過濾，結果跳到該回合並標示。刪除對話時一併刪索引 |

![f42](images/f42-chat-search.png)

### 43. 私有 registry 連線測試

| 項目 | 內容 |
|---|---|
| 現況 | 新增私有 npm、NuGet registry 後，要等 agent 安裝失敗才知道網址、憑證或 TLS 有問題 |
| 提案 | 清單每列一個「測試」：由 Portia 發出 (同實際路徑) 只打 metadata endpoint，結果分成 DNS、TCP、TLS、HTTP 狀態 (401、404)；不顯示回應內容與憑證，寫稽核 |
| 端點 | 只連使用者已登記的 registry 網址 |

![f43](images/f43-registry-test.png)

### 44. 設定遷移的差異預覽與還原

| 項目 | 內容 |
|---|---|
| 現況 | 鈴鐺只顯示「設定遷移待確認」與原因，套用前看不到 `settings.toml` 會怎麼變 |
| 提案 | 套用前顯示遷移前後的 diff (秘密欄位遮蔽)；套用時保留備份 (已有 `.bak-*`)，設定頁提供「還原上一次遷移」 |

![f44](images/f44-migration-diff.png)

### 45. Tool 權限模擬器

| 項目 | 內容 |
|---|---|
| 現況 | allow、ask、deny 分散在 managed-settings、使用者層級、Environment、Agent 四層，改規則前不知道某個呼叫最後會被允許還是擋下 |
| 提案 | 輸入一個呼叫 (例 `Bash(git push --force origin main)`)，依 Claude Code 的優先順序 (deny > ask > allow > mode) 列出每層命中的規則與最終結果；只計算，不執行 |

![f45](images/f45-permission-sim.png)

### 46. 對話每回合的用量、花費與每日上限

| 項目 | 內容 |
|---|---|
| 現況 | 事件有 `input_tokens`、`output_tokens`，但畫面沒有彙總；WebUI 對話不受任何花費上限 |
| 提案 | 對話頭顯示這段對話的 tokens 與花費 (`result` 事件的 `total_cost_usd`)，每回合一列；設定每日上限 (對話＋Auto 合計)，到上限拒絕新回合，不中斷進行中的回合。相關：第二批 29 (用量報表) |

![f46](images/f46-chat-usage.png)

## 功能

| # | 功能 | 現況 | 提案 |
|---|---|---|---|
| 47 | 對話匯出 | 對話只能在 WebUI 或 `uran chat show` 看，無法附到 Issue 或交接 | `uran chat export <id> --format md\|json` 與 WebUI 下載：使用者訊息、agent 回覆、tool 名稱與結果摘要；沿用已遮蔽的事件，不含權限詢問的完整輸入 |
| 48 | 對話轉成任務交給 Auto | 在對話裡討論出做法後，要自己到任務頁新增任務、重打一次需求 | 對話的「交給 Auto」：以最後幾句產生任務標題與內容 (可編輯)，指定 Agent，任務記下來源對話；Auto 執行時以 `--resume` 接續這段 session。不受信任的對話 (bug 101) 轉出的任務也標成不受信任 |
| 49 | 並行 tool 的權限詢問排隊 | 同一回合已有一個詢問等待時，第二個直接回「another permission prompt of this chat is waiting」(拒絕)，agent 平行呼叫 tool 時常被誤拒 | 每段對話最多排 N 個 (例 4) 詢問，畫面依序顯示；每個各自 10 分鐘逾時與 bind hash |
| 50 | 對話分支 (fork) | 想試另一種做法時只能在原對話接著說，前面的嘗試留在上下文裡 | 從任一回合「分支」：以 `claude --resume <session> --fork-session` 建立新對話，原對話不變；清單顯示來源 |
| 51 | WebUI 登記 repo、請 agent clone | WebUI 只能刪除 Agent 登記的 repo；新增要 agent 自己 `clone` 或用 CLI | Agent 頁「新增 repo」：選範圍內的 GitLab 專案 (經 oberon) 或輸入 workspace 內已存在的路徑，建立 clone 任務或直接登記；沿用 `uran repo` 的檢查 |
| 52 | 檔案編輯器儲存前 diff 與衝突合併 | Agent 的 CLAUDE.md、Tool 權限儲存時沒有基準版本，agent 同時修改會被蓋掉 (第二批 61) | 開檔時記 SHA-256，儲存時不同就顯示三方 diff (開檔時、目前檔案、我的版本)，讓使用者選擇或合併；儲存前也可先看 diff |
| 53 | draft note 送出前編輯 | WebUI 的 draft 只能「送出」或「刪除」；措辭不對要叫 agent 重寫 | draft 清單可編輯內容後再送出 (經 oberon 的 update draft note)；送出前同 `propose_reply` 檢查秘密與遮蔽記號、重新清洗，稽核記原文與最終內容的 SHA-256 |

## Agent Coding

| # | 功能 | 現況 | 提案 |
|---|---|---|---|
| 54 | 對話附加截圖與檔案 | 對話只能輸入文字；UI 的 bug 要用文字描述，錯誤 log 要整段貼上 | 輸入框可貼上或拖入圖片與文字檔 (大小上限、只限 png、jpg、txt、log)，存到 agent workspace 的暫存資料夾並在提示中給路徑，由 agent 以 Read 讀取；不經網路、對話刪除時一併刪除 |
| 55 | 提示範本 | 常用的指示 (「跑測試並修失敗的」「依 CONTRIBUTING 寫 commit」) 每次重打 | 使用者層級與 Agent 層級的範本，輸入框 `/` 叫出；範本存在 `~/.uran/claude/`，可含 `{repo}`、`{task}` 變數 |
| 56 | 對話中引用任務、MR、Issue | 要 agent 看某個 MR，得貼網址或專案路徑加 iid，agent 再自己 `read_mr` | 輸入框輸入 `#123` (任務)、`!34`、`group/proj!34`、`#issue` 時自動完成並在提示中附上結構化參照；只限範圍內的專案，內容仍由 agent 以 MCP tool 讀取 (不受信任內容的規則不變) |
| 57 | 回合結束的變更摘要與 commit 建議 | 回合結束只有最後一段文字；改了哪些檔案要另外打開「變更」分頁 | 回合結束時附一張卡片：改動的檔案與行數 (同變更分頁的 `git diff --stat`)、未追蹤的新檔，以及 agent 建議的 commit message；按鈕「請 agent commit」送出下一句 |

## Agent Review

| # | 功能 | 現況 | 提案 |
|---|---|---|---|
| 58 | `propose_reply` 的批次核准與回覆範本 | 每則提出的回覆都要單獨開啟、核准；常見的回覆 (「已修正於 abc123」「這是刻意的，原因…」) 每次由 agent 重寫 | 核准頁可勾選同一任務的多則回覆一次核准 (各自仍比對 SHA-256、各自稽核)；Agent 規則可附回覆範本，agent 以範本名稱提出 |
| 59 | review 留言的嚴重度標記與過濾 | agent 的 review 留言沒有一致的嚴重度，MR 作者分不出哪些必須改 | `comment` 增加 `severity` (blocking、should、nit、question)，由 core 加上固定前綴 (例 `**[blocking]**`，文字在 `notices.rs`)；`gitlab.mr.min_severity` 可不發出 nit；WebUI 的 draft 清單可依嚴重度過濾。相關：第二批 23 (Review 成果追蹤) |
| 60 | draft 預覽對照 MR diff 的行 | draft 清單只顯示留言文字與檔名、行號，判斷留言是否合理要另開 GitLab | draft 清單每則顯示它所在的 diff 片段 (前後 3 行，經 oberon 讀 MR diff)；行號已不在目前 diff 時標示「位置已過期」(相關：第二批 bug 56) |

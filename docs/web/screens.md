# WebUI 畫面

WebUI 各頁的用途與操作。行為、權限與安全設計見 [WebUI](README.md)。

路由用 hash，例如 `#/agents`。不認得的路徑回到總覽。畫面資料經[即時更新](README.md#即時更新)每 3 或 10 秒自動更新，不能關閉。

| 頁面 | 路徑 | 用途 |
|---|---|---|
| 登入 | | 帳號、密碼；嘗試太多次 (429) 時依 `Retry-After` 倒數，期間停用登入鈕 |
| 總覽 | `#/`、`#/?task=<id>` | 看系統狀態、各 Agent 在做什麼、哪裡要你處理 |
| 新增對話 | `#/chats/new[?agent=]` | 選 Agent、輸入第一句 (左側導覽的「新增對話」) |
| 排程 | `#/schedules` | [定期排程](schedules.md#排程頁) |
| 全部對話 | `#/chats` | 所有對話的清單 (搜尋、篩選) |
| 對話 | `#/chats/<id>[?side=<Thread id>]` | 與 Agent 對話、回答權限詢問；`side` 為右分割的 Thread |
| Agent | `#/agents` | Agent 清單 (設定 → 管理 Agent) |
| Agent 頁 | `#/agents/<名稱>[?section=<區塊>]` | 一個 Agent 的模式、設定、用量 |
| 任務 | `#/tasks[?id=<id>&status=&q=]` | 任務清單與詳情 |
| GitLab | `#/gitlab[?kind=&state=&project=&q=&item=]` | 讀寫 MR、Issue 與留言，指派給 Agent，見 [GitLab 頁](gitlab.md) |
| 核准 | `#/approvals[?status=&kind=&agent=&q=]` | 處理 agent 的核准請求 |
| 環境 | `#/environments` | 環境清單、listen 的 port、轉送 (設定 → 管理環境) |
| 環境頁 | `#/environments/<名稱>` | 一個環境的網域、套件、容器、Claude 設定 |
| | `#/environments/_new` | 新增環境 |
| 稽核紀錄 | `#/audit/<分頁>[?q=<關鍵字>]` | 主機稽核、Prospero 紀錄、log |
| 設定 | `#/settings/<分頁>` | 設定鍵、權限、白名單、Secret、Claude 設定、維護 |
| 設定 → Claude 編輯頁 | `#/settings/claude/memory`、`/settings`、`/statusline` | 編輯使用者層級的 Claude 設定 |
| 系統 | `#/system` | 容器的資源與 log |
| 用量分析 | `#/usage` | 哪些 session、模型、tool 用掉最多 token，以及原因 |

## 版面

- **頂列**：左側為導覽的開合、uran；右側為狀態、訂閱配額、鈴鐺 (待處理)、主題、使用者選單
    - 狀態：等待中、處理中、待核准、今天完成、今天失敗的數量 (同總覽處理序列與完成序列的資料：完成、失敗為今天以 `done`、`failed` 結束的任務數，不論由誰完成；取消、重新排入不算失敗)，即時更新；每個是連結，名稱與數字在 aria-label
        - 待核准：開核准頁；寬螢幕的單一對話開在右分割 (見[對話](#對話))。大於 0 時以黃底醒目並脈動 (減少動態時只變色)
        - 其他到[任務](#任務)：等待中、處理中為「未結束」，完成、失敗為「全部」
        - 寬度不夠時只留圓點與數字；窄螢幕併成一顆按鈕 (處理中與待核准數)，點了展開五項的選單
    - 訂閱配額：5 小時與 7 天各一個圓餅圖，各自為一顆與旁邊圖示同大小的按鈕，中間為已用的百分比，顏色為級數 (藍、黃、紅，門檻同總覽齒輪的設定，預設 70%、85%)；hover 時提示該窗口的已用、剩多久與重置時刻，點了回總覽
    - 使用者選單：稽核紀錄、用量分析、系統、設定 | 登出；待核准的瀏覽器通知在「設定 → 一般」的「這個瀏覽器」
    - 窄螢幕：不顯示 uran 標誌，改顯示目前的頁名；圓餅圖縮小。400 px 以下不顯示頁名
- **左側導覽**：上方為總覽、新增對話、全部對話、任務 (一律顯示)、排程、GitLab
    - 下方為對話清單 (最近有活動的在前，捲到底再載入 40 段)，分未封存與已封存兩群；已封存預設收起 (與全部對話頁共用開合，存在這個瀏覽器)
    - 篩選收在標題列的漏斗按鈕，點了以選單選：顯示 Thread (預設不列)、Agent (所有或一個)；套用中按鈕標示 (存在這個瀏覽器)
    - 狀態以 Agent 頭像的外框顏色表示：綠為待審查、藍為執行中、琥珀為等你回答、黑 (深色主題為白) 為閒置、紅為失敗、灰為已封存 (顏色為共用的狀態色 `--st-*`)；等你回答的另標「等你」並排在最上面。有[計畫](chats.md#計畫)的對話，外框為進度環 (長度為完成比例，顏色仍為狀態)，完成數在 title 與螢幕閱讀器
    - 每列右側的「⋯」(滑過、聚焦時出現；觸控螢幕一直顯示)：改名、封存 (沒有任務的)、取消封存、Agent
    - 執行中的對話，頭像外框有一段弧轉圈 (減少動態時不動)；等你回答的不動
    - 回合結束 (閒置、待審查、失敗) 後你還沒打開過的對話：標題加粗、列尾綠點 (失敗為紅點)，title 與螢幕閱讀器讀出「未讀」；打開即記為看過。紀錄只存在這個瀏覽器 (最多 300 段)，第一次使用前的都算看過
    - 收合時只留圖示
- **未儲存的修改** (設定、Agent、Environment、Claude 的檔案)：換頁或按上一頁時先確認「放棄 N 項未儲存的變更？」，取消就留在原頁；關閉或重新整理時由瀏覽器提醒。Agent 頁換區塊不問 (修改留著)。

## 頁面

### 總覽

- 頂端列：最後更新時間 (按 ↻ 立即更新)、時間範圍、自訂。時間範圍有 1 小時、24 小時、7 天。各狀態的任務數在[頂列](#版面)。
- 處理序列與完成序列的卡片：狀態在卡片頭右側 (完成序列含多久以前)，來源與時間併成一列，用量貼齊卡片底。執行中為「處理中」；只有要你處理的卡片 (待核准、卡住、對話等你回答或失敗) 加框。
- 卡片第一行固定為任務編號與標題 (只有待核准的卡片由 Agent 目前的任務取得標題)；待核准另起一行，以類型 icon 與中文名稱標示。
- 版面由 widget 組成，可排序、調大小、隱藏、重設。版面存在這個瀏覽器。
- 點 widget 標題、任務、Agent、Environment 或清單的列，在右側的側邊欄看詳細，不切頁。清單的列可用 Tab 移到、Enter 開啟 (螢幕閱讀器念出「按 Enter 在側邊欄看詳細」)。
- 資料來自總覽、總覽資料、系統、配額的 widget，標題旁顯示資料最後一次到達的相對時間 (即時更新只在內容改變時推送)；斷線或讀取失敗時變灰並加「已停止」。
- 用量由 hook 回報，訂閱配額由 agent 的 statusLine 回報。agent 可以偽造或不送，僅供參考。
- 處理序列與完成序列的 widget 設定可只看一個 Agent。
- 還沒有 Agent 時顯示「開始使用」：新增 Agent、設定 GitLab、Environment 的連結。

| Widget | 預設 | 內容 |
|---|---|---|
| 處理序列 | 顯示 | 每個執行中的任務回合一張卡片：任務、來源、剩餘時間、用量 |
| | | 到達時限 (`web.chat_minutes`) 時，daemon 停止這個執行 |
| | | Thread 的任務、在對話或 `uran agent` 的 session 中接手的任務各一張：狀態 (已排入、處理中、等你回答、待審查、閒置、失敗)，在對話 (含 Thread) 中處理的附連結；進行中的在前，待審查與閒置在後 |
| | | 每個未結束的任務只出現一次；clone、push 建立的 repo 任務不列 |
| | | 待核准可直接核准或拒絕，高風險的先確認，到期後停用 |
| | | 卡住的任務可取消，先確認 |
| | | 等待中的任務列出原因，要你處理才會動的以 `!` 標示 |
| 完成序列 | 顯示 | 最近 12 個結束的任務與結果，不論由任務回合、對話或 `uran agent` 的 session 完成；完成為綠、失敗為紅，取消、重新排入、停止為灰 |
| | | 來源標為任務執行、對話或 session；由任務回合或對話執行的另附執行時間與用量 |
| | | 任務結束指 `done`、`failed`、`cancelled`；任務回合沒有結束任務 (daemon 停止等) 也列出 |
| 系統 | 顯示 | CPU、RAM、HDD、Swap 的用量，依 Environment 與 Agent 分段 |
| | | 超過門檻時標示，預設提醒 70%、警示 85% |
| 任務 | 顯示 | 完成、失敗、待核准的數量與趨勢 |
| | | 待核准可核准、拒絕，高風險的先確認；點一列開它的任務，不屬於任務的開核准頁 |
| 安全事件 | 顯示 | 主機稽核最近 7 天的讀取誘餌、誘餌監看失敗、登入失敗 (含超過每分鐘上限)、秘密掃描；讀不到稽核時顯示「讀不到稽核紀錄」 |
| | | 以及 WebUI 登入失敗、秘密掃描擋下的 GitLab 操作 |
| Agent | 顯示 | 每個 Agent 的狀態、模型、任務、用量、活動 |
| Repo | 顯示 | GitLab mirror 與 agent 登記的 repo 的大小、最後更新 |
| | | agent repo 有沒有未提交、未推送的變更 |
| | | core 只在主機上讀 `.git`，不執行 git，見 [Task List](../tasks.md#repo-的狀態與大小) |
| Review 進度 | 顯示 | 最近 20 份 review checklist 的標記進度 |
| GitLab | 顯示 | agent 經 oberon 的操作，最新 200 筆 |
| 我的 GitLab | 顯示 | 待我 Review、我的 MR、指派給我、提到我，見 [GitLab 頁](gitlab.md#我的-gitlab-總覽-widget) |
| 追蹤 | 顯示 | 按 ☆ 追蹤的 MR、Issue 與新動態，見 [GitLab 頁](gitlab.md#追蹤-總覽-widget) |
| 網路 | 顯示 | 最近 24 小時 egress 的允許與拒絕 |
| | | 被封鎖的網域可[一鍵允許](components.md#顯示與操作)，加入全域白名單；只用自己清單的 Environment 不受影響，改連到那個 Environment 的頁面 |
| | | 要啟動報表容器，只在開啟時讀一次 |
| Logs | 顯示 | 各服務 log 的最後 100 行，可依等級篩選 |
| 訂閱配額 | 隱藏 | 5 小時與每週的已用百分比、重置時刻 (頂列也有) |
| Environment | 隱藏 | 容器狀態、Agent、CPU、RAM、Swap |
| Portia 套件 | 隱藏 | 最近 24 小時的套件請求與拒絕 |
| 轉送 | 隱藏 | 執行中的轉送；db 的顯示為「資料庫」，連到設定 → 資料庫 |
| 主機稽核 | 隱藏 | 24 小時內最新 8 筆，不含查看類事件 |

Agent 的狀態由上而下判斷：

| 條件 | 狀態 |
|---|---|
| 有待核准 | `waiting` |
| 有處理中的任務且開著 session | `working` |
| 開著 session | `session` |
| 其他 | `off` |

claim 中卻沒有 session 的任務標為卡住；clone、push 建立的 repo 任務只是持有 repo (session 結束後仍保留)，不算卡住；在對話 (含 Thread) 中處理的任務，兩個回合之間沒有 session，看對話的狀態，對話還開著就不算卡住。

### Agent

- 從「設定 → 管理 Agent」進入；麵包屑為「設定 › Agent」。
- 卡片：狀態、session 數、目前任務、Environment、CPU 與 RAM。
- 新增 Agent：輸入名稱、Environment。
- 已從設定移除、但仍有 session、claim 中的任務或待核准的 Agent，標「已移除」，收在卡片下方的「已移除」(預設收合)。在任務面板「釋放任務」取消它 claim 的任務。
- Agent 頁的設定 (模式、執行、Context、Tool) 有未儲存的變更時，儲存列固定在底部並顯示「有未儲存的變更」；換到其他區塊仍顯示，修改不會丟掉。
- 數字以千分位顯示 (例 `12,345`)。
- 新增 Agent、Environment 與改名：名稱邊輸入邊檢查，規則在 ⓘ。

### Agent 頁

- 左側選單切換區塊 (網址帶 `?section=`，只認一個參數與下列的區塊，其他回到總覽；沒帶時為模式)：模式 (`modes`)、執行 (`run`)、Context (`context`)、Tool (`tools`)、Tool 權限 (`permissions`)、CLAUDE.md (`claude`)、用量 (`usage`)、對話 (`chats`)、Repository (`repos`)、程序 (`procs`，有用量資料時才出現；沒有時回到模式)。窄螢幕為頂部的下拉。
- 模式：三張卡片 (垂直排列)，各有開關、一句說明與「出現在」哪裡。
    - 對話：固定開，不能關；未封存的對話數。出現在新增對話、全部對話、左側的對話清單。
    - 指揮：Thread 的 Agent 為自己 (一律可以) 與其他 Agent (不行、勾選的、全部，勾選的以 chip 勾選；不能勾自己)；最多幾層 (1、2、3)；代你核准 ([`approves`](../configuration.md#agents名稱)，以 chip 勾選；顯示 core 回傳的實際清單)。出現在對話頁右側的 Thread 面板，見 [Thread](threads.md#誰能指揮)。
    - 任務佇列：同時執行的任務 (1–8，見 [`parallel`](../configuration.md#agents名稱))；接未指派的任務依「設定 → 任務佇列」的接手權限。開著才輪詢 GitLab To-Do，自動建立任務，等你開始或由 Agent 接手。
    - 放寬 (開指揮、開任務佇列、多了可指揮的 Agent 或改成全部、加深層數、多了代你核准的請求；層數與範圍只在指揮開著時算) 儲存前先確認「放寬工作模式」，稽核記 `loosening`；收窄不必確認。
    - `modes`、`thread_depth`、`approves`、`effort`、`pending_approvals`、`pending_per_action` 只在改過時送出，省略時 core 保留原值 (其他欄位每次都送)。core 沒有回傳 `modes` 時，`coordinates` 有值視為開著指揮、任務佇列關著。
- 執行：Environment、模型、permission mode、Effort (預設與 `low`、`medium`、`high`、`xhigh`、`max`，見 `effort`)、Subagent 模型、等待核准上限與同一種操作上限 (見 [`pending_approvals`](../configuration.md#agents名稱)；調高先確認)、頭像。
  - 換到網域或套件較多的 Environment 時先確認，並列出多了什麼。前端不讀全域白名單，新 Environment 自己的項目已在全域時也會問。
  - 頭像：名稱的第一個字 (預設) 或 16 個圖示之一，見 [`icon`](../configuration.md#agents名稱)。導覽、對話、卡片的頭像都跟著換。
  - 模型：選單為預設、`opus`、`sonnet`、`haiku`、其他 (另一欄輸入 model ID)，格式見 [`model`](../configuration.md#agents名稱)。
  - Permission mode：沿用 settings.json、`default`、`acceptEdits`、`plan`、`auto`、`dontAsk`，見 [`permission_mode`](../configuration.md#agents名稱)。改成較寬鬆的 mode 時稽核記 `loosening`。選 `plan` 時以 `!` 提示任務做不完 (只能提出計畫)。
- Context：自動壓縮 (開啟、關閉，見 `compact`)、壓縮的 context 容量 (預設 400k、100k–500k、1M)、1M context、大檔分段讀 (預設、關閉、10k–100k bytes)，見 [`agents.<名稱>`](../configuration.md#agents名稱)。
- Tool：勾選要從這個 Agent 拿掉的 Claude Code 內建 tool，見 [`disabled_tools`](../configuration.md#agents名稱)。重新打開時稽核記 `loosening`。
- 模式、執行、Context、Tool 共用一個「儲存 Agent 設定」。
- 編輯 `/workspace/<agent>/CLAUDE.md` 與 Tool 權限 `settings.json`。儲存時帶開頁時內容的 SHA-256；之後檔案被改過 (例如 Agent 自己修改) 就拒絕，不蓋掉別人的修改。
- 打開頁面不啟動 Environment 的容器：容器沒在執行或被誘餌鎖住時，`CLAUDE.md` 顯示原因並停用編輯，開始 session 後重新整理才看得到內容；編輯到一半時停止的，草稿留著，照常可以儲存；其他設定照常顯示。
- 用量：近 7 天各 model 的 token、各 tool 與 skill 的次數。近 24 小時有超過 2 分鐘的任務回合卻沒有回報時，警示 hook 可能無效。
- 新對話：開一段[對話](#對話)。
- 這個 Agent 未封存的對話。
- 負責的 Repository：它以 `checkout`、`clone`、`link_repo` 登記的 repo (push 只能推這些)。刪除登記先確認，不刪檔案。
- 改名：規則同 [`uran agent --rename`](../cli/agents.md#uran-agent)。有未儲存的修改時，對話框說明改名會捨棄它們 (環境相同)。
- 刪除：輸入 Agent 名稱確認後，刪除設定與 Tool 權限，保留 workspace 與其中的 `CLAUDE.md`。

### 對話

行為見[對話](chats.md)。

- **全部對話** (`#/chats`)：搜尋標題、依 Agent 篩選；分未封存與已封存 (預設收起) 兩群，狀態以頭像外框顏色表示 (同左側導覽)；等你回答的 (含有 Thread 等你的主對話) 排在最前；主對話的 Thread (含下層的) 縮排在它底下。最多列最近有活動的 200 段，還有更舊的時以 `!` 標示。
- **新增對話** (`#/chats/new`，Agent 頁帶 `?agent=`)：同 Claude 網頁版，不開對話框。直接輸入第一句，輸入框下方選 Agent，旁邊標出 Agent 開著的工作模式 (指揮、任務佇列；只開對話時不標)，並顯示 Agent 設定的模型 (沒有設定時為「預設模型」)。`?agent=` 的 Agent 不存在時顯示「找不到 Agent」，不改選其他 Agent。清單讀不到時顯示錯誤與「重試」；一個 Agent 都沒有時連到「新增 Agent」。
- **對話頁** (`#/chats/<id>`)：標題列為標題、狀態、任務、「停止」與「⋯」選單。對話不存在或已刪除時顯示原因與「全部對話」連結。
    - 頂列的「待核准」(寬螢幕)：開在右分割 (`?side=approvals`，同核准頁的待核准與篩選，篩選不寫進網址)，再按一次關閉；窄螢幕開核准頁。
    - 「⋯」：顯示所有 tool 呼叫、內容寬度 (窄、標準、寬、全寬，存在這個瀏覽器)、在新視窗開啟、Agent、Environment、封存 (先確認) 或取消封存。
    - 在新視窗開啟：安裝成 App 時開成另一個 App 視窗；從系統再次啟動 App 也開新視窗 (manifest 的 `launch_handler` 為 `navigate-new`)。所有視窗共用一條[即時更新](README.md#即時更新)。
    - tool 呼叫預設隱藏，只顯示執行中的一個 (名稱與經過時間，每秒更新)；連續的 tool 呼叫與 Thread 操作折疊成一列，例如「3 個 tool 呼叫」，點了展開。正常的回合結束不顯示，失敗的顯示原因。Agent 的文字只有表情，或表情加「收到」這類沒有資訊的短句時不顯示為回覆，改以表情標在使用者 (或主對話) 最後一則訊息的右下角。
    - 標題列下方為[計畫](chats.md#計畫)：完成數、進度條與進行中的項目，點了列出所有項目 (勾選清單)。
    - Agent 以頭像 (名稱的第一個字或設定的圖示，顏色由名稱決定) 與名稱區分。
    - 輸入框：Enter 送出，Shift+Enter 換行，輸入法組字中的 Enter 不送出。回合進行中仍可輸入，送出的排入 (最多 5 則)，顯示在輸入框上方，可逐則取消；回合結束後合併送出。還沒送出的文字換頁後仍在 (新對話的第一句也是)，只留在記憶體，登出或重新整理時清除。
    - 已封存的對話沒有輸入框，原位置為「取消封存」。
    - 權限詢問顯示在對話內，按「允許」或「拒絕」，並顯示剩餘時間。
    - 鍵盤焦點：送出後離開輸入框，失敗時回到輸入框；回答權限詢問後在那張卡片；開啟右分割時在 Thread 的標題，關閉後回到原來的卡片。
    - 捲動：在底部時跟著最新內容；往上看時不捲，右下角顯示「回到最新」，有新內容時為「有新內容」，有權限詢問時為「等你回答」。往上看時新內容不移走正在看的。送出訊息後回到最新；展開內容時停在原處。
    - 訊息清單為 `role="log"`，螢幕閱讀器讀出新加入的內容 (載入與「顯示較早的」不讀)。
- **主對話與 Thread**：主對話中開出的 Thread 為卡片 (頭像、標題、「任務 #N · Agent · model · effort」、狀態、計畫的勾選清單；執行中的預設展開，其他收起只顯示「n/m」)。主對話右側為 Thread 面板 (預設收起，有等你處理的 Thread 時自動打開；卡片只顯示進行中的那一項與「還有 n 項 · 展開」)；點 Thread 時以左右分割在右側開啟 (`?side=`)，中間的分隔線可拖曳或以方向鍵調整寬度 (320–960 px，存在這個瀏覽器；主對話至少留 480 px，不夠寬時各一半)，「⋯ → 開成整頁」切換成整頁。Thread 的頁面左上角有「< 主對話」。見 [Thread](threads.md#對話頁)。
- 窄螢幕，或對話區窄於 640 px (平板開著左側導覽)：沒有右分割，點 Thread 開成整頁；不顯示 Thread 面板。

### 任務

- 頂端不放說明列 (說明一律收在 ⓘ，見[共用元件](components.md)的 Callout)。
- 流程列 (窄螢幕收成一行摘要：佇列中、處理中、今天完成／失敗，點了展開)：自動接單 (開著任務佇列的 Agent，沒有時為「關閉 (不輪詢 To-Do)」，連到「設定 → 任務佇列」；旁邊的 ⓘ 說明任務是什麼、對話中 clone、push 的 repo 不列在這裡) → 來源 (近 24 小時建立的任務依主對話、GitLab、手動計數) → 佇列中 (與等你回答的數量) → 處理中 → 今天完成／失敗 (同頂列；下方為最近 7 天失敗而交給你處理的數量) → 執行中的 Agent (連到 Agent 頁)。佇列中、等你回答、處理中、完成、失敗、要你處理各自連到對應的狀態篩選。
- 狀態篩選：未結束 (預設)、要我處理 (等你回答，或 Agent 交給人處理)、處理中、失敗、全部；後四個的網址為 `status=human`、`running`、`failed`、`all`。除了未結束與全部，都在最新的 200 筆內篩選。
- 清單的欄位：ID、標題、類型 (MR、Issue、自訂)、來源、狀態、Agent、對話、結果、建立時間；窄螢幕只留標題、狀態、Agent。
    - 來源：主對話 (Thread 的任務，帶主對話的標題)、`Thread #<父任務>`、GitLab (含由 MR、Issue 建立的)、手動、Agent。
    - 對話：執行它的對話 (任務帶的對話優先，否則為 claim 它的對話)，Thread 標「Thread」；沒有對話、處理中的為「任務回合」。
    - Thread 的任務接在父任務下方並縮排 (最多 3 層)；依欄位排序時不縮排。
    - clone、push 自動建立的 repo 任務 (`repo`) 不列。
- 新增、取消，把 `failed`、`cancelled` 的任務重新排入；`done`、`failed`、`cancelled` 的任務可[重新開啟](../tasks.md#重新開啟) (Thread 的任務取消封存那段 Thread，主對話已封存時顯示原因)。
- 取消 (清單的批次與任務面板的「釋放任務」) 先確認。批次逐筆送出，中途失敗時停止，訊息寫已完成幾個、哪個失敗。
- 清單為最新的 200 筆 (新的在前)，即時更新。任務有變動時，面板重新讀取事件。
- 欄位標題 ID、狀態、Agent、建立時間可排序 (再按反向)；狀態依處理中、佇列中、失敗、完成、已取消。
- 篩選寫在網址 (`?status=all&q=`，預設值不寫)，重新整理、分享連結、開關任務面板後保留。三個鍵 (`id`、`status`、`q`) 各一次，有任何不合格的鍵或值時整個忽略。
- 沒有任務時「沒有資料」下方有「新增任務」。對話框填過內容時，關閉前先確認。
- 標題篩選：停止輸入 300 ms 後由 core 篩選 (不分大小寫，比對遮蔽後的標題)，200 筆以外的舊任務也找得到。
- `#/tasks?id=<id>` 開清單以外的舊任務時，由任務詳情讀出任務本身。
- 不受信任的任務在狀態欄標「⚠ 不受信任」(title 為 `untrusted`)，開著任務面板時也看得到。「立即開始」先列出來源與標題，勾選「我看過來源與內容，仍要開始」才能送出 (預設不勾)。
- 立即開始、指派、批次分派、交給其他 Agent、轉移只列開著任務佇列的 Agent；都沒開時說明原因並連到「設定 → 工作模式」。
- 排隊中已指派的任務在 Agent 欄標「指派給 <Agent>」，只能由它開始；保留中的任務標「確認中」「等待回答」「等待核准」，「立即開始」停用並說明原因。
- 結果欄與面板的停止原因、面板的事件以中文顯示，原文在 title；不認得的事件照原文。內部紀錄 (`branch_head`) 只在稽核列出。
- 清單窄於 640px (手機、平板、開著任務面板)：只有選取、標題、狀態、Agent；標題最多兩行，狀態的標籤換行，其他在任務面板。
- 任務面板：任務 ID、來源的 MR 或 Issue 連結旁有複製鈕。
- 寬度不足時依序隱藏次要欄位 (結果，類型與建立時間，來源，ID 與對話)，標題欄保留最小寬度；過長的 Agent 名稱省略。
- 由 MR 或 Issue 建立：類型、專案、iid、Agent、內容。不指定 Agent 時任何 Agent 依 `claim` 權限接手。
- 專案欄貼上 MR、Issue 的網址時自動填入類型、專案與 iid。只接受 `gitlab.url` 之下的網址 (前綴位元組完全相等)；其他主機、未設定 `gitlab.url`、`.`、`..`、編碼過的路徑一律拒絕。
- 「等待回答」：agent 以 `ask_human` 提問。在任務面板回答後，任務重新排隊給提問的 agent。打到一半的回答換任務、換頁後仍在，登出或重新整理時清除。
- 「需要人接手」：agent 以 `request_human_takeover` 交給人。任務為 `failed`，結果以 `needs a human: ` 開頭。
- 點任務開[任務面板](components.md#共用元件)：內容、結果、事件時間軸、GitLab 連結、跳到稽核。
- 任務面板可重新排入，claim 中的任務可轉移給開著任務佇列的其他 Agent (Thread 的任務不行，跟著 Thread)。
- 失敗或取消的任務在面板列出下一步，依失敗原因排序，第一個為主要按鈕：

| 失敗原因 | 下一步 (依序) |
|---|---|
| 需要人接手 (`needs a human: `) | 看 log、交給其他 Agent、重新排入 |
| 逾時 | 交給其他 Agent、重新排入、看 log |
| 其他、取消 | 重新排入、交給其他 Agent、看 log |
| Thread 的任務 (任何原因，含 `done`) | 重新開啟、看 log |

- **交給其他 Agent**：選原本以外的 Agent，先重新排入，再由它[立即開始](chats.md#開始)；開始失敗時任務留在佇列。沒有其他 Agent 時不顯示
- **看 log**：任務有對話時開對話 (「看對話紀錄」)，否則開稽核的任務事件
- **重新開啟**：Thread 的任務只有這個 (不重新排入、不交給其他 Agent：任務綁在那段 Thread)；`done` 的其他任務也有「重新開啟」(回到佇列)

<!-- -->

- `queued` 的任務可「立即開始」：選 Agent，或接續它的一段對話。條件見[開始](chats.md#開始)。
- 任務有對話時可「繼續對話」。
- 完成的 MR 任務可「建立 amend 任務」，把 MR 與 review 結果指定給 Agent 修改。
- MR 任務的面板有「Bot 的 draft note」(`gitlab.mr.comment_draft`)：按「檢視 draft note」才向 GitLab 讀取。
    - **清單**：位置 (檔案與行號、回覆討論串、MR 留言) 與內容，純文字，最多 20 則，另顯示總數
    - **來源**：不是本任務 (進行中或已完成) 建立的另加標籤：「任務 #N」「任務 #N (已結束)」「本任務已結束」「來源不明」，可能是過時的審查意見
        - 任務取消、失敗或被新的 commit 取代時 draft 保留，不自動刪除
    - **只送出本任務的**：有標籤的 draft 時才顯示，只送出本任務的，先確認
    - **全部送出**：只送出清單上列出的 (之後才新增的不送)，先確認，事實：數量、送出後公開且無法改回 draft
        - 含有標籤的 draft 時，確認訊息警示，事實逐則列出它們的來源、位置與內容
        - 超過 20 則時停用，以提示說明先刪除或在 GitLab 上分批送出
        - 中途失敗時顯示錯誤「已送出 n／N 則」與原因，提示重新載入清單確認
    - **刪除**：逐則，先確認，事實：位置、內容的前 200 字元、無法復原

<!-- -->

- GitLab 連結只用 `gitlab.url` 之下的 https 網址。

### 排程

見[排程頁](schedules.md#排程頁)。

### 核准

- 從頂列的「待核准」進入，顯示待核准數。
- 即時更新：CLI、其他分頁處理或到期的核准自動更新。
- 待核准的卡片：類型 (icon 與中文名稱，例如推送、套件申請、開 MR；不認得的照原文)、剩餘時間 (自動倒數，剩不到 10 分鐘時標色)、Agent、任務、摘要。篩選的類型也用中文名稱；篩選後沒有符合的項目時可「清除篩選」。
- 分頁列跟在卡片後面；只有一頁且筆數不多時不顯示。同一任務有多筆時分組 (組頭為任務連結、Agent、筆數)，先到期的在前，不受信任的內容另加警示。
- 篩選寫在網址 (`?status=done&kind=&agent=&q=`，預設值不寫)，重新整理或分享連結後保留。四個鍵各一次，有任何不合格的鍵或值時整個忽略，用預設值。
- 主對話代你核准的在 30 秒後才生效：待核准的卡片與通知倒數，可以「取消」。
- 高風險的核准先確認，取消時不送出。
- 處理一筆後清單往上移，500 ms 內按鈕停用，避免連按時核准到下一筆；鍵盤焦點移到下一筆的標題 (沒有時為上一筆)。總覽的待核准卡片也一樣。
- 關鍵字 `#<編號>` 只找那一筆。
- 處理後的訊息寫編號、動作、Agent，例如 `已核准 #12 推送 (main)`，附「在稽核查看」(任務事件的 `approval_approved <id>`、`approval_denied <id>`)。
- 排序：待核准為先到期 (預設)、建立時間、Agent；已處理為建立時間 (預設，新的在前)、狀態、Agent。同一任務的核准仍分在一組，標題列出其中的 Agent。排序不寫在網址。
- 核准 `package`、`transfer`、`forward` 時直接套用。
- Agent 的回覆 (`reply`)：按「審查並核准」開審查對話框，核准前一定先看過內容。總覽的待核准卡片也一樣。

| 回覆的審查 | 行為 |
|---|---|
| 預覽 | markdown 的安全預覽，規則見[資料驗證](validation.md) |
| 編輯 | textarea，預覽跟著更新；送出前檢查空白、64 KiB、看不見的字元 |
| 核准 | 有改才送編輯後的內容，按鈕為「核准編輯後的回覆」；沒改為「核准並發出」；編輯後的內容像金鑰時[先警告](gitlab.md#內容像金鑰) |
| 拒絕 | 直接送出 |
| 關閉 | 改過內容時先確認「放棄對回覆的修改？」 |

- 已處理的新建立的在前，列上的時間為建立時間，並標出由誰決定 (由你決定、自動 (權限模式)、主對話)；摘要顯示第一行，點了展開全文。可依狀態、類型、Agent、關鍵字篩選。

| 風險 | 動作 |
|---|---|
| 高 | 不受信任的內容、force push、push 觸發 CI、approve、轉送 |
| 中 | 套件、相關 MR、範圍外的 MR、`claim`、`transfer`、大 MR、回覆 `reply` |
| 低 | Agent 的提問 `ask`、其他 |

核准 `ask` 只代表同意。

### Environment

- 卡片：網域與套件的模式與數量、套件請求、生命週期、所屬 Agent、容器狀態。
- Listen 的 port：容器內正在 listen 的 TCP port 與程序名稱 (agent 容器自報，僅供參考；取不到時空白)。
- 卡片的 Agent 以 chip 顯示，點了到 Agent 頁。
- 轉送：只轉到主機的 `127.0.0.1`，主機 port 要 1024 以上。Agent 可以 `request_forward` 要求。每個 port 一個「轉送」選單，選暫時或永久；容器 port 在 1024 以下時永久停用 (只能暫時轉到其他主機 port)。還沒開始的轉送以標籤顯示：容器沒在執行時為「等待容器」，執行中時為「port 被占用」，ⓘ 說明每 30 秒重試。轉送的表格列出主機 port 與容器 port，連結用主機 port。
  - 暫時：確認時選 1–480 分鐘與主機 port (預設同容器 port；容器 port 在 1024 以下或已被轉送時空白，要自己填)，到期自動停止。
  - 停止或到期時，已建立的連線 (WebSocket、HMR 等) 也一併中斷。
  - 永久：確認後寫進設定，重啟後仍轉送。停止前確認，一併從設定移除。
- 新增 Environment。
- 從「設定 → 管理環境」進入；麵包屑為「設定 › 環境」。
- Environment 頁：使用中的 Agent 以連結顯示，點了到 Agent 頁。

### Environment 頁

- 頂端的區段導覽：網域、套件、容器、Claude 設定 (新增時沒有)。
- 設定：網域、套件、清單外的套件請求、容器的生命週期與閒置分鐘數。名稱只在新增時設定，不能與既有的同名。有未儲存的變更時，儲存列固定在底部。不含 CLAUDE.md，它在 Claude 設定區段另外儲存。
- 新增含子網域或 `*` 的項目，或由「只用自己的」改成也用全域白名單時，儲存前先確認。
- 繼承全域時清單停用，不檢查，不合格的清單不送出。生命週期為「一直執行」時閒置分鐘數停用、不檢查。
- 改名：規則同 [`uran env rename`](../cli/agents.md#uran-env)。`default` 不能改名，暫時轉送與對話跟著改名。
- 刪除：輸入 Environment 名稱確認，永久與暫時轉送、`~/.uran/environments/<名稱>/` 一併移除。規則同 [`uran env remove`](../cli/agents.md#uran-env)：`default`、有 Agent 使用、被誘餌鎖住的不能刪除。
- Claude 設定：建立後才有。編輯 Environment 層的 `CLAUDE.md`、`settings.json`，高風險欄位要確認。
- [讓 Agent 修改](components.md#共用元件)期間停用 Claude 設定的編輯。

### 稽核紀錄

- 從使用者選單進入。分頁 (在頁面上方)：摘要、主機、任務事件、Tool、拒絕的操作、網站、套件、任務執行、Daemon log。Prompt 只在 `uran audit`。
- 摘要的 Tool 呼叫、拒絕的操作、對外連線、套件請求可點，到對應分頁。
- 主機：內容的 `key=value` 拆成欄位，認得的欄位名稱以中文顯示 (原名在 title)；來源欄已有的 `via`、`source` 不重複。「原文」在下一列展開 `key=value` 原文。
- 任務事件：由任務的「稽核」「看 log」連過來時，時間預設為 90 天 (其他為 7 天)。
- 主機：依時間、類別、來源、事件、關鍵字篩選。事件輸入中文名稱 (有建議清單) 或代碼。類別預設為變更與登入，來源分 CLI、WebUI、daemon。
- Tool、拒絕的操作：依時間、Agent、關鍵字篩選。
- 網站、套件：被封鎖的列可[一鍵允許](components.md#顯示與操作)。
- 列依日期分組：每天一列日期，時間欄只寫時分秒。
- 主機事件與 uran 的 Tool 以中文顯示，原本的名稱在 title；不認得的照原文。

### 用量分析

- 從使用者選單進入。資料來自 hook 回報的用量 (金額依[單價](../tasks.md#用量回報-hook)估算)；session 以 Claude Code 的 session id 合併 (WebUI 對話的多個回合算一個)。
- 篩選：期間 (1、5、24 小時，7、30 天；每格 1 分鐘到 1 天)、Agent、模型 (換期間後不在資料中時當成全部，勾選的 session 相同)、搜尋 session 或標題；勾選 session 後合計、依模型與 Breakdown 只算勾選的 (可多選，上方列出，可逐一取消)，Sessions 仍列出全部；沒有符合時可「清除篩選」。
- 總覽：Sessions、Total tokens、Cache hit (cache read ÷ (input + cache read + cache write))、金額、output。
- 趨勢：每格的 cache read、cache write、output、input 堆疊，加上 Cache hit 折線。
- Breakdown：四種 token 的比例；cache write 另分 1 小時與 5 分鐘 TTL。
- 依模型、依 tool (次數、失敗)、Sessions (勾選、依 token、金額或 Cache hit 排序；Cache hit < 90% 標紅)。
- 篩選 Agent、模型、關鍵字或勾選 session 時：依模型改由篩選後的 session 彙總 (用過多個模型的 session 整段算在最後用的模型)；趨勢與依 tool 無法依 session 分，標示「全部 session (不受篩選影響)」。
- Session 超過 200 個時只列 token 最多的 200 個，標示「前 200 個，共 N 個」：沒有篩選時合計含全部 (同趨勢與依模型)，篩選後只算列出的並註明。不同 Agent 的同一個 session id 分開列、分開勾選。
- 匯出 JSON：目前篩選的資料，只含 metadata；有篩選時不含 tool。
- Session 詳細 (點 session 標題，捲到頁尾的詳細)：由 transcript 讀出每次 API 呼叫
    - 總覽 (含 subagent 的 token、金額、Cache hit、最大 context、壓縮次數、subagent 數)
    - 時間軸：context 折線、output 柱，標出壓縮、subagent 啟動、超過 1 萬字元的 tool 結果
    - 診斷：context 一步暴增、沒有壓縮、subagent 用 Opus、大的 tool 結果、cache 重寫，各附建議
    - 依 tool 的結果大小、各 subagent 的模型與用量
    - 找不到 transcript (已刪除、舊的紀錄) 時只顯示總計

### 設定

從使用者選單進入。所有區塊都以左側選單切換 (沒有頁內的分頁或區段導覽)：一般、工作模式 (`modes`)、任務佇列 (`queue`)、Agent、GitLab (子項目：MR、Issue (`gitlab-mr`)；Push 與留言 (`gitlab-push`))、權限、資料庫、WebUI、網路白名單、套件白名單、私有 registry、管理 Agent、管理環境 (各自的頁面，進去後左側選單仍在)、Secret、Claude、維護、版本。

- 工作模式：對話、指揮、任務佇列三張說明卡，與 Agent × 模式的表 (對話一律勾選；指揮 (其他 Agent／層數)；任務佇列 (同時執行))。每列連到該 Agent 頁的模式 (`?section=modes`)。表上的勾選直接儲存那個 Agent (其他欄位維持原值)；開啟指揮或任務佇列時先確認「放寬工作模式」，稽核記 `loosening`。層數、其他 Agent、同時執行數在 Agent 頁修改。讀不到的 Agent 顯示「—」與「重試」，不影響其他列。
- 任務佇列：頂部列出開著任務佇列的 Agent (連到 Agent 頁)；沒有 Agent 開著時寫明不輪詢 GitLab To-Do (GitLab tool 照常可用)。下方為「從 GitLab 建任務」的設定 (鍵名同 `gitlab.*`，只是換位置)：MR 審查、Issue 處理的開關、觸發種類與觸發 label；可觸發的人 (`gitlab.trigger_users`，MR、Issue 各自的)；不受信任的建立者；輪詢間隔；接手未指派的任務 (`gitlab.perm.claim`)。
- GitLab：連線、範圍與信任的使用者；MR、Issue 子項目為變更檔案上限、相關 MR 上限、留言先存 draft 與各自信任的使用者；Push 與留言子項目為分支前綴、force push 的分支、留言可見度、前後綴、狀態 label。

- 一般：另有「這個瀏覽器」的核准通知 (存在這個瀏覽器，不寫進設定)。

- 每個設定鍵旁的 ⓘ 說明做什麼、預設、副作用。
- 唯讀的鍵以純文字顯示。待確認的鍵旁顯示「待確認：<提議的值>」(恢復預設時為「恢復預設」)、ⓘ (在終端機執行 `uran confirm` 才套用) 與「取消」；輸入框仍是目前的值，見[設定](README.md#設定)。取消只重讀設定，其他未儲存的修改留著。
- 要 `uran start` 才生效的鍵，儲存後提示，包括所有 `gitlab.*` 與 Secret；`gitlab.*` 另寫明[收緊的立即生效](../gitlab/configuration.md)。
- 儲存前先重讀設定：同一個設定在編輯期間已在別處 (CLI、其他分頁) 改成其他值時，列出兩邊的值再確認。
- 儲存列顯示「N 項變更」或「沒有變更」。有未儲存的變更時，換分頁或離開設定先確認 (見[版面](#版面))。
- 邊輸入邊檢查：記憶體 (數字加 k、m、g，至少 512m)、CPU (大於 0、最多 1024)、名稱、JSON (錯誤時標行號)。輸入框有長度上限。
- 觸發者 (任務佇列) 與信任的使用者 (GitLab) 分開設定，ⓘ 說明差別：觸發者可觸發任務、@bot 的留言是指示；信任的使用者只讓內容可信、只當參考。
- 任務佇列的三個觸發者下方顯示[條款提示](components.md#顯示與操作)；條款提示與待處理的「前往設定」連到任務佇列。GitLab 的三個項目與任務佇列儲存前先以 `config.check` 檢查，會停止處理 GitLab 任務時先確認「停止處理 GitLab 任務」(列出名單與條款連結)。只是警告，不擋儲存。
- 資料庫：「轉送到主機」，主機 port 預設 15432，暫時 (選分鐘) 或永久 (確認)；轉送中的可停止，永久的先確認。資料庫未啟用時轉送區停用 (變淡)，標題旁的 `!` 說明要先啟用並 `uran start`；不顯示密碼。
- `agent.lsp` 勾選 C# 時顯示會執行 repo 程式的警告，稽核記 `loosening: true`。
- 白名單：加入含子網域或 `*` 時先確認範圍；移除前先確認並列出名稱，移除後仍被其他含子網域的項目允許時說明是哪一筆；逐筆送出，中途失敗時停止並說明已移除幾個、哪個失敗。Claude Code 必要的網域不能勾選。加入對話框的 ⓘ 以輸入的網域舉例符合哪些主機。網路白名單沒有萬用字元：輸入 `*.` 開頭時即時提示改輸入網域並勾選「含子網域」(也包含網域本身)。`host:port` 加入前說明範圍，移除、暫停前確認，並說明會重建 egress、中斷連線。
- 網路白名單、套件白名單、維護的欄位標題可排序 (再按反向)；預設照伺服器的順序。
- 網路白名單的「狀態」欄：允許或已暫停，旁邊的按鈕暫停或恢復 (見 [`uran network pause`](../cli/policy.md#uran-networkuran-package))；恢復前先確認。`api.anthropic.com`、`platform.claude.com` 沒有暫停按鈕。
- 套件白名單：[學習模式](components.md#顯示與操作)的開始、結束、勾選學到的套件。與常見套件或白名單只差一點的名稱標示疑似 typosquat；下載過它、但只用自己清單的 Environment 標示「仍會擋」。一次最多套用 500 個，已選數旁顯示上限，超過時標紅且不能套用。下載紀錄達到上限 (可能遺漏) 或有名稱不合法而略過的套件時，上方顯示提醒。
- Secret：已設定的只顯示「設定於 YYYY-MM-DD」，未設定的為「未設定」；不回填、不顯示輸入的值。每個 Secret 的 ⓘ 說明用途與刪除方式 (WebUI 不能刪除，用終端機的 `uran secret unset`)。
- 建立 token 的連結 (新分頁)：
    - `github`：GitHub fine-grained PAT 的範本網址，帶入名稱、說明與 Contents 讀寫 (agent 只以 git over HTTPS clone、push)；repository 由使用者在 GitHub 頁面選。
    - `gitlab-bot-token` 與「設定 → GitLab」的 Bot 帳號列：`<gitlab.url>/-/user_settings/personal_access_tokens`，帶入名稱與說明。GitLab 設定頁依輸入中的網址產生。
    - `gitlab.url` 未設定或不是單純的 https 網址 (帳密、query、fragment、其他 scheme) 時不產生連結。GitLab 的連結只帶入名稱與說明，預設用 fine-grained token：沒有預填權限的網址，要勾的權限顯示在提示裡；太舊的 GitLab 改用 legacy token 的 `api` scope。
- 設定的表單第一次載入時顯示骨架列，不顯示空白的值。
- 私有 registry：依生態系分組的清單 (放不下時一筆兩行)、新增、移除、調整順序，規則同 [`uran package upstream`](../cli/policy.md#私有套件-registry)。新增與 CLI 要 `--yes` 的移除、順序先確認。私有 registry 的選項「轉向公有時查下一個」(`public_redirect`) 預設關閉，ⓘ 說明 dependency confusion，開啟先確認。憑證只能寫入，更換時移除後重新新增；憑證的 ⓘ 依生態系與認證方式說明格式與取得方式 (以 Nexus 為例：Basic 為 `帳號:密碼`，npm 的 Bearer 以 `npm login` 取得 token)。
- 等待確認的設定遷移在待處理 (鈴鐺) 套用。確認對話框列出放寬的項目。
- WebUI：登出其他 session (完成後顯示登出幾個)，看最近 30 天的最新 20 筆登入紀錄。除了 `web.idle_minutes`、`web.max_hours`、`web.chat_minutes`、`web.chat_images`、`web.self_wakes` 都唯讀，密碼只顯示最後變更時間。
- 權限：每個 GitLab 操作一列 (接手未指派的任務在任務佇列)，選允許、詢問、拒絕，見 [GitLab 設定](../gitlab/configuration.md)；「Bash 指令」有兩列規則的[權限模式](../configuration.md#權限模式) (定義 alias 等、臨時換套件來源)，以 CLI 逐條設成不同時顯示「各規則不同」。放寬時確認，稽核記 `loosening`。
- 維護：每個 mirror 的專案、大小、最後 fetch 時間、使用的 repo 數。沒有 repo 使用的可刪除 (先確認)，登記已移除但資料夾還在的 repo 也算使用；10 分鐘內 fetch 過的不能刪。大小一次最多走訪 200,000 個項目、2 秒，超過時是下限；最後 fetch 時間沒變時沿用 10 分鐘內算過的值。
- 版本：唯讀，uran 與 agent 容器內的 Claude Code、Playwright、Chromium。agent image 超過 `agent.image_max_age_days` 時標「建議重建」，旁邊是重建指令 `uran start --rebuild` 與複製鈕。

Claude 分頁：使用者層級 `CLAUDE.md`、`settings.json`、status line 腳本的預覽與編輯，以及 Skill、Rule、Plugin 與 Marketplace。下次 `uran start` 生效。

- **新增的來源**：GitHub、範圍內 GitLab 的 repo、`tree`、`blob` 網址
    - `github:`、`gitlab:` 加 `@<commit SHA>` 或 `:<分支或 tag>`
    - `<plugin>@<marketplace>`
    - 分支與 tag 先解析成 commit SHA
- **放了多個 Skill 的資料夾**：預覽列出每個項目，一次全部加入，規則見 [`uran claude add`](../cli/claude.md#uran-claude)
- **預覽**：先列出檔案，再按「加入」或「取代」
    - hook、MCP server 等會執行程式的內容，直接顯示檔案內容
    - 每個檔案顯示 16 KiB、合計 128 KiB，超過的截斷並標示
    - 10 分鐘內有效，只能用一次
    - 二進位檔標示「二進位」；會執行程式的仍顯示內容，看不懂的 byte 以替代字元顯示
    - 最多列出 50 個檔案 (會執行程式的都列)，其他只顯示數量；清單超過 128 KiB 時，列不下的會執行程式的檔案數寫在最前面
    - 預覽最多保留 4 筆、內容合計 96 MiB，超過時捨棄較舊的
- **確認**：會執行程式或有二進位檔時，要輸入來源的 repo 才能加入，例如 `acme/kit`
    - 大小寫、空白都要相同
- **更新**：以分支、tag、marketplace 加入的可「更新」
    - 以固定 commit 加入的可「換 commit」
    - 預覽與確認同新增
- **移除**：先確認
- **主機上的路徑**：只能在終端機以 [`uran claude add`](../cli/claude.md#uran-claude) 加入
- **Marketplace**：登錄、瀏覽、移除，移除先確認
    - 移除後已加入的 plugin 保留
    - 瀏覽列出 plugin 的狀態，可加入或更新，流程同新增

### 設定 → Claude 編輯頁

- 整頁編輯使用者層級的 `CLAUDE.md`、`settings.json` 或 status line 腳本。
- 改到 hooks、permissions、env、apiKeyHelper 等高風險欄位時先列出，確認後才寫入，同 `uran agent --edit-claude`。
- status line 只有全域。它屬於 `hooks/`，新增、修改、移除都要確認。清空後儲存就移除，恢復預設的狀態列。

### 系統

- 從使用者選單進入。
- 每個 uran 容器的狀態、CPU、RAM、Swap、網路、PIDs、Port (寫第一個與其他的數量，提示列出全部)。放不下時 Swap、網路、PIDs、Port 移到服務名稱下方，再窄時不畫長條，手機寬度時 CPU、RAM 也移到下方。
- 整台的 RAM、Swap、CPU 從執行中的 agent 容器讀取：default 優先，沒在執行時用其他 Environment 的容器。
- Agent 的 RAM 以所在 Environment 容器的上限為 100%。
- 點服務名稱看 log，100、500、1000 行。
- 有設定已變更的 Environment 容器時列在上方，按「套用」重建。有 session 的等 session 結束後重建；失敗的列出原因，不影響其他的。

## 共用元件、顯示與操作

見 [components.md](components.md)。

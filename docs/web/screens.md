# WebUI 畫面

WebUI 各頁的用途與操作。行為、權限與安全設計見 [WebUI](README.md)。

路由用 hash，例如 `#/agents`。不認得的路徑回到總覽。畫面資料經[即時更新](README.md#即時更新)每 3 或 10 秒自動更新，不能關閉。

| 頁面 | 路徑 | 用途 |
|---|---|---|
| 登入 | | 帳號、密碼 |
| 總覽 | `#/`、`#/?task=<id>` | 看系統狀態、各 Agent 在做什麼、哪裡要你處理 |
| Agent | `#/agents`、`#/agents?view=todos` | Agent 清單、所有未完成的 todo |
| Agent 頁 | `#/agents/<名稱>` | 一個 Agent 的設定、監督、規則、用量 |
| Auto | `#/auto` | 開關 Auto、分派順序、等待中的任務 |
| 任務 | `#/tasks`、`#/tasks?id=<id>` | 任務清單與詳情 |
| 核准 | `#/approvals` | 處理 agent 的核准請求 |
| Environment | `#/environments` | Environment 清單、listen 的 port、轉送 |
| Environment 頁 | `#/environments/<名稱>` | 一個 Environment 的網域、套件、容器、Claude 設定 |
| | `#/environments/_new` | 新增 Environment |
| 稽核紀錄 | `#/audit/<分頁>[?q=<關鍵字>]` | 主機稽核、Prospero 紀錄、log |
| 設定 | `#/settings/<分頁>` | 設定鍵、白名單、Secret、Claude 設定 |
| 設定 → Claude 編輯頁 | `#/settings/claude/memory`、`/settings`、`/statusline` | 編輯使用者層級的 Claude 設定 |
| 系統 | `#/system` | 容器的資源與 log |

## 頁面

### 總覽

- 頂端列：各狀態的任務數、訂閱配額、最後更新時間 (按 ↻ 立即更新)、時間範圍。時間範圍有 1 小時、24 小時、7 天。
- 處理序列與完成序列的卡片：狀態在卡片頭右側 (完成序列含多久以前)，來源與時間併成一列，用量貼齊卡片底。執行中為「處理中」；只有要你處理的卡片 (待核准、卡住) 加框。
- 版面由 widget 組成，可排序、調大小、隱藏、重設。版面存在這個瀏覽器。
- 點 widget 標題、任務、Agent、Environment 或清單的列，在右側的側邊欄看詳細，不切頁。
- 用量由 hook 回報，訂閱配額由 agent 的 statusLine 回報。agent 可以偽造或不送，僅供參考。

| Widget | 預設 | 內容 |
|---|---|---|
| 處理序列 | 顯示 | 每個執行中的 Auto session 一張卡片：任務、來源、剩餘時間、用量 |
| | | 到達每個任務的分鐘數時，daemon 停止這個執行 |
| | | 待核准可直接核准或拒絕，高風險的先確認，到期後停用 |
| | | 卡住的任務可取消，先確認 |
| | | 等待中的任務列出原因，要你處理才會動的以 `!` 標示 |
| 完成序列 | 顯示 | 最近 12 筆結束的執行與結果 |
| 系統 | 顯示 | CPU、RAM、HDD、Swap 的用量，依 Environment 與 Agent 分段 |
| | | 超過門檻時標示，預設提醒 70%、警示 85% |
| 任務 | 顯示 | 完成、失敗、待核准的數量與趨勢 |
| | | 待核准可核准、拒絕，高風險的先確認 |
| 安全事件 | 顯示 | 主機稽核最近 7 天的讀取誘餌、誘餌監看失敗 |
| | | 以及 WebUI 登入失敗、秘密掃描擋下的 GitLab 操作 |
| Agent | 顯示 | 每個 Agent 的狀態、模型、Auto、任務、用量、活動 |
| Repo | 顯示 | GitLab mirror 與 agent 登記的 repo 的大小、最後更新 |
| | | agent repo 有沒有未提交、未推送的變更 |
| | | core 只在主機上讀 `.git`，不執行 git，見[架構](../architecture.md#repo-的狀態與大小) |
| Review 進度 | 顯示 | 最近 20 份 review checklist 的標記進度 |
| Supervisor | 顯示 | 時間範圍內最近 20 筆指導 |
| GitLab | 顯示 | agent 經 oberon 的操作，最新 200 筆 |
| 網路 | 顯示 | 最近 24 小時 egress 的允許與拒絕 |
| | | 被封鎖的網域可[一鍵允許](#顯示與操作)，加入後所有 Environment 都能連線 |
| | | 要啟動報表容器，只在開啟時讀一次 |
| Logs | 顯示 | 各服務 log 的最後 100 行，可依等級篩選 |
| 訂閱配額 | 隱藏 | 5 小時與每週的已用百分比、重置時刻 |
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
| Auto 開啟中，沒有任務 | `idle` |
| Auto 開啟中，有任務 | `working` |
| 其他 | `off` |

claim 中卻沒有 session 的任務標為卡住。

### Agent

- 卡片：狀態、session 數、目前任務、Environment、Auto 剩餘時間、CPU 與 RAM、待辦數。
- 新增 Agent：輸入名稱、Environment。預設並行數 1、每個任務 15 分鐘、沒有規則。
- 新增 Supervisor：另勾選監督的 Agent，建立前確認。
- 全部停止：確認後停止所有 Agent 的 Auto。
- 已從設定移除、但仍有 session、claim 中的任務或待核准的 Agent，標「已移除」。在任務面板「釋放任務」取消它 claim 的任務。
- 待辦分頁：所有 Agent 未完成的 todo，唯讀，由 agent 以 MCP 管理。

### Agent 頁

- 設定：Environment、並行數、每個任務的分鐘數、模型、permission mode。
  - 模型：選單為預設、`opus`、`sonnet`、`haiku`、其他 (另一欄輸入 model ID)，格式見 [`model`](../configuration.md#agents名稱)。
  - Permission mode：沿用 settings.json、`default`、`acceptEdits`、`plan`、`auto`、`dontAsk`，見 [`permission_mode`](../configuration.md#agents名稱)。改成較寬鬆的 mode 時稽核記 `loosening`。
- 監督：勾選它監督的 Agent，或監督它的 Agent，只有兩層，見 [Supervisor](../architecture.md#supervisor)。
- 新增監督關係先確認，稽核記 `loosening`。supervisor 可以看被監督 Agent 的任務、todo、tool 使用，並送建議給它。
- Auto 規則：類型、專案、群組。
- 編輯 `/workspace/<agent>/CLAUDE.md` 與 Tool 權限 `settings.json`。
- 打開頁面不啟動 Environment 的容器：容器沒在執行或被誘餌鎖住時，`CLAUDE.md` 顯示說明而不是內容，這段文字不能儲存；其他設定照常顯示。
- 用量：近 7 天各 model 的 token、各 tool 與 skill 的次數。近 24 小時有超過 2 分鐘的 Auto 執行卻沒有回報時，警示 hook 可能無效。
- 開啟或停止 Auto。
- 改名：規則同 [`uran agent --rename`](../cli.md#uran-agent)。
- 刪除：確認後刪除設定與 Tool 權限，保留 workspace 與其中的 `CLAUDE.md`。

### Auto

- [條款風險](#顯示與操作)使 GitLab 任務停止處理時，頂端顯示警告。
- 每個 Agent 各自開關，見[開啟 Auto](#顯示與操作)。
- 分派順序：上移、下移立即儲存。
- 等待中的任務與原因：保留中、沒有 Agent 的規則符合、Auto 沒開、不受信任等待核准、忙碌。core 的原因以中文顯示，不認得的照原文。
- 執行紀錄，與主機稽核 7 天內的開關紀錄。

### 任務

- 新增、取消，把 `failed`、`cancelled` 的任務重新排入。
- 取消 (清單的批次與任務面板的「釋放任務」) 先確認。批次逐筆送出，中途失敗時停止，訊息寫已完成幾個、哪個失敗。
- 清單與任務面板即時更新。任務有變動時，面板重新讀取事件。
- 不受信任的任務在狀態欄標 `untrusted`，開著任務面板時也看得到。
- 由 MR 或 Issue 建立：類型、專案、iid、Agent、內容。不指定 Agent 時由 Auto 的規則挑選。
- 專案欄貼上 MR、Issue 的網址時自動填入類型、專案與 iid。只接受 `gitlab.url` 之下的網址 (前綴位元組完全相等)；其他主機、未設定 `gitlab.url`、`.`、`..`、編碼過的路徑一律拒絕。
- 「等待回答」：agent 以 `ask_human` 提問。在任務面板回答後，任務重新排隊給提問的 agent。
- 「需要人接手」：agent 以 `request_human_takeover` 交給人。任務為 `failed`，結果以 `needs a human: ` 開頭。
- 點任務開[任務面板](#共用元件)：內容、結果、事件時間軸、GitLab 連結、跳到稽核。
- 任務面板可重新排入，claim 中的任務可轉移給其他 Agent。
- 完成的 MR 任務可「建立 amend 任務」，把 MR 與 review 結果指定給 Agent 修改。
- MR 任務的面板有「Bot 的 draft note」(`gitlab.mr.comment_draft`)：按「檢視 draft note」才向 GitLab 讀取。

| draft note | 行為 |
|---|---|
| 清單 | 位置 (檔案與行號、回覆討論串、MR 留言) 與內容，純文字，最多 20 則，另顯示總數 |
| 全部送出 | 只送出清單上列出的 (之後才新增的不送)，先確認，事實：數量、送出後公開且無法改回 draft |
| | 超過 20 則時停用，以提示說明先刪除或在 GitLab 上分批送出 |
| | 中途失敗時顯示錯誤「已送出 n／N 則」與原因，提示重新載入清單確認 |
| 刪除 | 逐則，先確認，事實：位置、內容的前 200 字元、無法復原 |
- GitLab 連結只用 `gitlab.url` 之下的 https 網址。

### 核准

- 即時更新：CLI、其他分頁處理或到期的核准自動更新。
- 待核准的卡片：動作、剩餘時間、Agent、任務、摘要。先到期的在前，不受信任的內容另加警示。
- 高風險的核准先確認，取消時不送出。
- 核准 `package`、`transfer`、`forward` 時直接套用。
- Agent 的回覆 (`reply`)：按「審查並核准」開審查對話框，核准前一定先看過內容。總覽的待核准卡片也一樣。

| 回覆的審查 | 行為 |
|---|---|
| 預覽 | markdown 的安全預覽，規則見[資料驗證](README.md#資料驗證) |
| 編輯 | textarea，預覽跟著更新；送出前檢查空白、64 KiB、看不見的字元 |
| 核准 | 有改才送編輯後的內容，按鈕為「核准編輯後的回覆」；沒改為「核准並發出」 |
| 拒絕 | 直接送出 |
- 已處理的新建立的在前，列上的時間為建立時間。可依狀態、類型、Agent、關鍵字篩選。

| 風險 | 動作 |
|---|---|
| 高 | 不受信任的內容、force push、push 觸發 CI、approve、轉送 |
| 中 | 套件、相關 MR、範圍外的 MR、`claim`、`transfer`、大 MR、回覆 `reply` |
| 低 | Agent 的提問 `ask`、其他 |

核准 `ask` 只代表同意。

### Environment

- 卡片：網域與套件的模式與數量、套件請求、生命週期、所屬 Agent、容器狀態。
- Listen 的 port：容器內正在 listen 的 TCP port。
- 轉送：只轉到主機的 `127.0.0.1`，port 要 1024 以上。Agent 可以 `request_forward` 要求。
  - 暫時：確認時選 1–480 分鐘，到期自動停止。
  - 永久：確認後寫進設定，重啟後仍轉送。停止前確認，一併從設定移除。
- 新增 Environment。

### Environment 頁

- 設定：網域、套件、清單外的套件請求、容器的生命週期與閒置分鐘數。名稱只在新增時設定。
- 繼承全域時清單停用，不檢查，不合格的清單不送出。生命週期為「一直執行」時閒置分鐘數停用、不檢查。
- 改名：規則同 [`uran env rename`](../cli.md#uran-env)。`default` 不能改名，暫時轉送跟著改名。
- 刪除：先確認，永久與暫時轉送、`~/.uran/environments/<名稱>/` 一併移除。規則同 [`uran env remove`](../cli.md#uran-env)：`default`、有 Agent 使用、被誘餌鎖住的不能刪除。
- Claude 設定：建立後才有。編輯 Environment 層的 `CLAUDE.md`、`settings.json`，高風險欄位要確認。
- [讓 Agent 修改](#共用元件)期間停用 Claude 設定的編輯。

### 稽核紀錄

- 分頁：摘要、主機、任務事件、Tool、拒絕的操作、網站、套件、Auto log、Daemon log。Prompt 只在 `uran audit`。
- 主機：依時間、類別、來源、事件、關鍵字篩選。類別預設為變更與登入，來源分 CLI、WebUI、daemon。
- Tool、拒絕的操作：依時間、Agent、關鍵字篩選。
- 網站、套件：被封鎖的列可[一鍵允許](#顯示與操作)。

### 設定

分頁：一般、Agent、GitLab、Auto、資料庫、WebUI、網路白名單、套件白名單、Secret、Claude、Mirror、版本。

- 每個設定鍵旁的 ⓘ 說明做什麼、預設、副作用。
- 唯讀的鍵不能改。待確認的鍵旁顯示「待確認」與「取消」，見[設定](README.md#設定)。
- 要 `uran start` 才生效的鍵，儲存後提示，包括所有 `gitlab.*` 與 Secret。
- GitLab 的三個信任的使用者下方顯示[條款提示](#顯示與操作)。儲存前先以 `config.check` 檢查，會停止處理 GitLab 任務時先確認「停止處理 GitLab 任務」(列出名單與條款連結)。只是警告，不擋儲存。
- 資料庫：「轉送到主機」，主機 port 預設 15432，暫時 (選分鐘) 或永久 (確認)；轉送中的可停止，永久的先確認。資料庫未啟用時不能轉送，不顯示密碼。
- `agent.lsp` 勾選 C# 時顯示會執行 repo 程式的警告，稽核記 `loosening: true`。
- 白名單：加入含子網域或 `*` 時先確認範圍。
- 套件白名單：[學習模式](#顯示與操作)的開始、結束、勾選學到的套件。與常見套件或白名單只差一點的名稱標示疑似 typosquat。
- Secret：已設定的只顯示設定日期，不回填、不顯示輸入的值。
- WebUI：登出其他 session，看最近 30 天的最新 20 筆登入紀錄。除了 `web.idle_minutes`、`web.max_hours` 都唯讀，密碼只顯示最後變更時間。
- Mirror：唯讀，每個 mirror 的專案、大小、最後 fetch 時間。
- 版本：唯讀，uran 與 agent 容器內的 Claude Code、Playwright、Chromium。agent image 超過 `agent.image_max_age_days` 時警示。

Claude 分頁：使用者層級 `CLAUDE.md`、`settings.json`、status line 腳本的預覽與編輯，以及 Skill、Rule、Plugin 與 Marketplace。下次 `uran start` 生效。

| 操作 | 行為 |
|---|---|
| 新增的來源 | GitHub、範圍內 GitLab 的 repo、`tree`、`blob` 網址 |
| | `github:`、`gitlab:` 加 `@<commit SHA>` 或 `:<分支或 tag>` |
| | `<plugin>@<marketplace>` |
| | 分支與 tag 先解析成 commit SHA |
| 預覽 | 先列出檔案，再按「加入」或「取代」 |
| | hook、MCP server 等會執行程式的內容，直接顯示檔案內容 |
| | 每個檔案顯示 16 KiB、合計 128 KiB，超過的截斷並標示 |
| | 10 分鐘內有效，只能用一次 |
| 確認 | 要輸入來源的 repo 才能加入，例如 `acme/kit` |
| | 大小寫、空白都要相同 |
| 更新 | 以分支、tag、marketplace 加入的可「更新」 |
| | 以固定 commit 加入的可「換 commit」 |
| | 預覽與確認同新增 |
| 移除 | 先確認 |
| 主機上的路徑 | 只能在終端機以 [`uran claude add`](../cli.md#uran-claude) 加入 |
| Marketplace | 登錄、瀏覽、移除，移除先確認 |
| | 移除後已加入的 plugin 保留 |
| | 瀏覽列出 plugin 的狀態，可加入或更新，流程同新增 |

### 設定 → Claude 編輯頁

- 整頁編輯使用者層級的 `CLAUDE.md`、`settings.json` 或 status line 腳本。
- 改到 hooks、permissions、env、apiKeyHelper 等高風險欄位時先列出，確認後才寫入，同 `uran agent --edit-claude`。
- status line 只有全域。它屬於 `hooks/`，新增、修改、移除都要確認。清空後儲存就移除，恢復預設的狀態列。

### 系統

- 每個 uran 容器的狀態、CPU、RAM、Swap、網路、PIDs、Port。
- 點服務名稱看 log，100、500、1000 行。
- 有設定已變更的 Environment 容器時列在上方，按「套用」重建。有 session 的等 session 結束後重建。

## 共用元件

| 項目 | 行為 |
|---|---|
| 左側導覽 | 總覽、Agent、Auto、任務、核准、Environment、稽核紀錄、系統、設定 |
| | 核准旁顯示待核准數 |
| 待處理 | 頂列的鈴鐺 (使用者選單左邊)：項目數，有嚴重的為紅；點開為清單，見[待處理](#顯示與操作) |
| | 一列一項：`!` (紅為嚴重、黃為注意)、說明與時間、到處理頁面的按鈕、× 略過 24 小時 |
| | 略過的收在清單下方，可「還原」；存在這個瀏覽器 (`uran.alerts.dismissed`) |
| | 誘餌檔的鎖與條款風險不能略過；誘餌檔的鎖「解除」先確認 |
| 使用者選單 | 核准通知、登出 |
| 主題 | 系統、淺色、深色 |
| 任務面板 | 在任務頁與總覽的右側開啟 |
| 確認對話框 | 放寬、刪除類的操作：一句警示，加上一列一項的事實 |
| Callout | 同 GitHub 的 alert (說明、注意、警告)，一直顯示在頁面上；只用於條款提示 (其他說明放在 ⓘ) |
| 檔案編輯區 | `CLAUDE.md`、`settings.json` (含 Tool 權限) 與 status line 的上方有 Toolbar |
| | 「格式整理」：`settings.json` 以 2 個空白縮排，不是 JSON 時顯示錯誤、內容不變；`CLAUDE.md` 統一換行、去行尾空白、壓連續空行、標題與清單前後補空行，code block 內不動 |
| | 「放大」：全畫面編輯，右上角「縮小」或 Esc 關閉 |
| 生效時機 | 全域與 Environment 的 `CLAUDE.md`、`settings.json`：新的 session 立即生效，不必重建容器 |
| 設定的層級 | 每個 `CLAUDE.md`、`settings.json` 的編輯處可展開層級表 |
| | 層級見 [configuration.md](../configuration.md#claude-設定的層級) |
| 讓 Agent 修改 | 在 Environment 頁的 Claude 設定，開始前確認分鐘數 1–480 |
| | 等待開始或修改中可「結束」 |
| | 待檢視時並排前後差異，另外標示高風險欄位 |
| | 可捨棄或套用，有高風險欄位時先確認 |
| | 階段見 [configuration.md](../configuration.md#讓-agent-修改-environment-的-claude-設定) |

## 顯示與操作

| 項目 | 行為 |
|---|---|
| 待處理：`pending.list` | agent image 過舊 |
| | 網路白名單有現在不允許的網域 |
| | 設定遷移待確認 |
| | GitLab 啟用但 bot token 未設定 |
| | 待確認的設定提案 |
| | 學習模式待勾選 |
| | 需要 `uran start` (`start_needed`)：執行中的 core daemon 讀入的設定與現在的不同 |
| | 誘餌檔被碰到而停止的 Environment 數 |
| | Agent 等待回答的提問數 (`questions`)，「回答」開最早的提問所屬的任務面板 |
| 待處理：鈴鐺另列 | 訂閱配額的 5 小時或每週用到 80% 以上；重置時間已過的區間視為未知，不列 |
| | 條款風險：[Claude 訂閱的觸發者限制](../architecture.md#claude-訂閱的觸發者限制)使 GitLab 任務停止處理 (警告 A、D)，附「前往設定」與條款連結；條件消失後不再列出 |
| | 設定已變更、待重建的 Environment 容器 |
| | review checklist 還有未標記的項目 |
| 條款提示 | `terms.get` 的結果，名單為純文字 |
| | 設定 → GitLab 的信任的使用者下方：停止時為警告 (紅)，Claude 訂閱且只有一人時為說明 (灰) |
| | Auto 頁頂端：停止時為警告 |
| 待核准提醒 | 分頁標題 `(N) uran` |
| | 開啟使用者選單的「核准通知」後，筆數增加時發瀏覽器通知，只寫筆數 |
| 開啟 Auto | 每個 Agent 各自開啟 |
| | 確認對話框：一句風險 |
| | 事實：處理的任務、同時執行、ask 視為拒絕、核准仍需要 |
| | 分鐘數 1–1440，預填 `auto.duration_minutes` |
| | GitLab 未就緒時另提醒 |
| | 條件同 `uran auto start <agent> --yes`：Agent 已設定 |
| | 沒有規則時只處理指定給它的任務 |
| | 稽核記 `loosening: true` |
| 學習模式 | 開始前確認：一句風險，期間內不阻擋任何套件 |
| | 分鐘數 1–60 |
| | 稽核記 `loosening: true` |
| | 勾選的套件必須是這次學到的，core 重讀報表確認 |
| | 「全選」略過疑似 typosquat 的列 |
| | 「全部捨棄」確認後才送出 |
| | 到期後第一次以 `learn.review` 讀學到的套件時恢復阻擋 |
| | 恢復前先寫一筆 `settings_changed`：`op: end`、`reason: expired` |
| 一鍵允許：網站 | 只有因不在白名單而被封鎖的列 |
| | port 80、443，CONNECT 為 443 |
| | 其他 port 的封鎖加白名單也無效 |
| | 去掉 port 後以網域規則檢查 |
| 一鍵允許：套件 | 只有 `deny:not-allowlisted`，以套件規則檢查 |
| 一鍵允許：確認 | 對話框提醒「名稱來自 agent 的請求，請確認確實需要」 |
| | 網域含 `xn--` 或非 ASCII 字元時，另外標示可能仿冒 |
| | 確認後經網路與套件白名單的 API 加入，同設定頁 |

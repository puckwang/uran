# 功能提案：第二批 (剩 19 項，21～40)

基準：`master` (a7eae52)。只列目前程式、`docs/` 與 [第一批](features.md) (1～20) 都還沒有的功能。介面類附 mockup：以 mock e2e server 的 WebUI 為底，換掉頁面內容後截圖，右下角標 `MOCKUP`。

2026-12-10 對照 `feature/quirky-lovelace-fcndl0` (4a6c2fd) 移除已實作的 21 (頂列鈴鐺已列出待處理、提問與權限詢問)；38 刪掉與 roadmap「CI 回饋」重疊的 pipeline 失敗。

## 總表

| # | 分類 | 功能 | 價值 | 工作量 | 畫面 |
|---|---|---|---|---|---|
| 22 | 介面 | Claude 設定的版本紀錄、diff 與還原 | 中 | 中 | [f22](images/f22-claude-history.png) |
| 23 | 介面 | Review 成果追蹤 (採納、反駁、未處理) | 高 | 大 | [f23](images/f23-review-outcomes.png) |
| 24 | 介面 | GitLab 連線診斷與 token 到期提醒 | 高 | 小 | [f24](images/f24-gitlab-diagnose.png) |
| 25 | 介面 | Auto 每週排程 | 高 | 中 | [f25](images/f25-auto-schedule.png) |
| 26 | 介面 | 網路白名單的暫時允許 (期限) | 中 | 小 | [f26](images/f26-network-ttl.png) |
| 27 | 介面 | 複製 Environment | 中 | 小 | [f27](images/f27-env-copy.png) |
| 28 | 介面 | 鍵盤快捷鍵 | 中 | 小 | [f28](images/f28-keyboard.png) |
| 29 | 介面 | 用量報表 (依 Agent、專案、任務類型) | 中 | 中 | [f29](images/f29-usage-report.png) |
| 30 | 功能 | Auto 分派溢出到下一個符合的 Agent | 中 | 小 | — |
| 31 | 功能 | 失敗任務依原因自動重試 | 高 | 中 | — |
| 32 | 功能 | Portia 執行期的套件冷卻期 | 高 | 中 | — |
| 33 | 功能 | 套件白名單的版本範圍與封鎖版本 | 中 | 中 | — |
| 34 | 功能 | macOS 原生通知 | 中 | 小 | — |
| 35 | 功能 | 設定備份與還原 (`uran backup`、`restore`) | 高 | 中 | — |
| 36 | 功能 | `uran doctor` | 中 | 小 | — |
| 37 | Agent Coding | 計畫先行關卡 (先核准計畫再寫 code) | 高 | 中 | — |
| 38 | Agent Coding | MR 衝突、落後 → 後續任務 | 中 | 中 | — |
| 39 | Agent Review | 依路徑的 review 重點 | 高 | 小 | — |
| 40 | Agent Review | MR 風險分級與分派 | 中 | 中 | — |

建議先做：21、24、31、32、35、39 (降低漏看、失敗與供應鏈風險，工作量不大)。

## 介面

### 22. Claude 設定的版本紀錄、diff 與還原

| 項目 | 內容 |
|---|---|
| 現況 | 使用者層級、Environment、Agent 的 CLAUDE.md 與 settings.json 都是原地覆寫；稽核只記 sha256，改壞了無法比對或退回。Agent 也能修改自己的 CLAUDE.md (bug 61) |
| 提案 | 每次寫入時在 `~/.uran/history/` 保留一份 (每個檔案 50 版)，記錄來源 (WebUI、CLI、Agent 提議並核准)；畫面可比較任兩版、下載、還原 (還原也是新版本並寫稽核) |

![f22](images/f22-claude-history.png)

### 23. Review 成果追蹤

| 項目 | 內容 |
|---|---|
| 現況 | 只知道 review 了幾個 MR、花多少 token；不知道留言有沒有用 |
| 提案 | oberon 輪詢時讀 bot 留言所在 discussion 的狀態 (resolved、作者回覆、之後的 commit 是否改到該行)，core 只存數字與分類，不存留言內文。依 Agent 顯示採納、反駁、未處理的比例，與最常被反駁的類型，一鍵加進該 Agent CLAUDE.md 的「不要做」 |
| 端點 | 同一個 `gitlab.url`，沒有新的外部端點 |

![f23](images/f23-review-outcomes.png)

### 24. GitLab 連線診斷與 token 到期提醒

| 項目 | 內容 |
|---|---|
| 現況 | token 過期或 bot 被移出專案時，任務一個個失敗才發現；沒有地方看 token 的 scope、到期日與 bot 在各專案的角色 |
| 提案 | 診斷頁列出：連線 (TLS、延遲)、bot 帳號、token scope 與到期日 (`GET /personal_access_tokens/self`)、輪詢狀態、API 速率與 429 次數；範圍內每個專案的 bot 角色 (`/projects/:id` 的 permissions) 與可做的事。到期前 14 天列入總覽「待處理」 |
| 端點 | 只用已核准的 `gitlab.url`，經 egress-oberon |

![f24](images/f24-gitlab-diagnose.png)

### 25. Auto 每週排程

| 項目 | 內容 |
|---|---|
| 現況 | Auto 只能手動開一段時間 (`--minutes`，最長 1,440 分鐘)，要夜間或週末跑就得每天記得開 |
| 提案 | 每週時段 (例：週一至五 22:00～07:00)，各自指定 Agent、並行數與每任務時限；daemon 在時段開始時寫入 Auto 視窗 (同手動開啟)，結束時停止派發新任務。Mac 睡眠時錯過的時段不補跑；配額超過門檻時跳過該時段並列入待處理 |

![f25](images/f25-auto-schedule.png)

### 26. 網路白名單的暫時允許

| 項目 | 內容 |
|---|---|
| 現況 | `uran network allow` 一律永久；查一次文件的網站開了就忘記關 |
| 提案 | `uran network allow <網域> --for 2h` 與 WebUI 的期限選項 (1 小時、2 小時、今天、7 天、永久)；到期由 daemon 移除並寫稽核。清單顯示剩餘時間與加入者 |
| 前提 | 先修 bug 80 (改用 `squid -k reconfigure`)，否則每次到期都重建 egress、切斷所有連線 |

![f26](images/f26-network-ttl.png)

### 27. 複製 Environment

| 項目 | 內容 |
|---|---|
| 現況 | 新增 Environment 一律從空白開始，自訂的網域、套件白名單、CLAUDE.md、settings.json、資源上限都要逐項重設 |
| 提案 | 清單的「複製」：選要複製的項目 (永久轉送預設不複製，避免 port 衝突)，建立後寫一筆稽核列出複製了什麼 |

![f27](images/f27-env-copy.png)

### 28. 鍵盤快捷鍵

| 項目 | 內容 |
|---|---|
| 現況 | 只有 Esc 關閉對話框；核准多筆時要逐一移動滑鼠 |
| 提案 | 清單：j／k 移動、Enter 展開、x 勾選、a／d 核准或拒絕 (仍跳確認框)、/ 搜尋、r 重新整理；g＋字母切換頁面；? 顯示說明。輸入框有焦點時不觸發，不提供跳過確認的快捷鍵 |
| 相關 | 第一批功能 9 (⌘K 指令面板) 可共用同一個按鍵處理 |

![f28](images/f28-keyboard.png)

### 29. 用量報表

| 項目 | 內容 |
|---|---|
| 現況 | 總覽只有訂閱配額與 Agent 的累計 token；看不出哪個專案、哪類任務最花錢，也不能匯出 |
| 提案 | 依期間、Agent、專案、任務類型彙總每日 token、每任務 token 與失敗率，可下載 CSV；資料來自既有的 hook 用量 (`usage` 表，僅供參考)，保留 90 天。用來找出該先補 CLAUDE.md 或建置配方 (第一批功能 16) 的專案 |

![f29](images/f29-usage-report.png)

## 功能

| # | 功能 | 現況 | 提案 |
|---|---|---|---|
| 30 | Auto 分派溢出 | `auto.rs` `target_agent` 交給第一個符合規則的 Agent，它的 Auto 沒開或滿載時就等 (文件寫明的行為)；其他 Agent 閒著 | 規則加 `spill = true`：第一個 Agent 不可用時交給下一個符合且 Auto 開著、有名額的 Agent；Auto 歷程記錄溢出的原因 |
| 31 | 失敗任務依原因自動重試 | Auto 的失敗一律 `fail_task`，要人「重新排入」；daemon 重啟 (第一批 bug 12)、容器啟動失敗、API 過載或限流也一樣 | 失敗原因分為暫時性 (daemon 重啟、容器、API 5xx／429、oberon 未連線) 與任務本身 (agent 回報失敗、逾時)；暫時性的以退避重試最多 N 次，期間不改 GitLab 的 needs-human label，用完才標失敗 |
| 32 | Portia 執行期冷卻期 | `agent.npm_min_age_days` 只在建置 agent image 時以 `npm install --before` 套用；agent 執行期經 Portia 安裝的套件 (npm、PyPI、NuGet) 拿得到剛發佈幾分鐘的版本 | Portia 改寫 metadata 時濾掉發佈未滿 N 天的版本 (npm 的 `time`、PyPI 的 `upload_time`、NuGet 的 `published`)；可對個別套件設例外 (需核准)；被濾掉的版本寫稽核，learn 模式一併顯示 |
| 33 | 套件白名單的版本範圍與封鎖版本 | Portia 白名單只比對名稱 (glob)，核准 `lodash` 就允許所有版本，已知被植入惡意程式的版本也一樣 | 白名單項目可帶版本範圍 (`lodash@^4.17.21`) 與封鎖清單 (`event-stream@3.3.6`)；metadata 只回傳允許的版本，下載封鎖版本時拒絕並寫稽核 |
| 34 | macOS 原生通知 | 只有瀏覽器通知，WebUI 分頁沒開就收不到 | daemon 在主機以 `osascript` 的 `display notification` 發通知 (核准、提問、誘餌、任務失敗)；內容只含種類與數字 (同 `notices.rs`)，點擊開 WebUI；不需外部端點，可在設定關閉 |
| 35 | 設定備份與還原 | 換 Mac 或資料目錄壞掉時，只能手動複製 `~/.uran`；tasks.db 遷移也沒有備份 (bug 89) | `uran backup <檔案>`：settings.toml、agents、environments、claude、`tasks.db` (以 `VACUUM INTO` 取一致的快照)，不含 secrets 與 TLS 私鑰；`uran restore` 檢查版本、列出會覆蓋的內容並確認，寫稽核 |
| 36 | `uran doctor` | 出問題時要逐一查 `uran status`、`uran logs`、容器引擎與資料目錄 | 一次檢查並列出修法：容器引擎與 compose 版本、VM 的 CPU／RAM 是否小於 `agent.memory`、磁碟、資料目錄權限、殘留的鎖與 session (bug 69、81)、daemon stamp、image 是否過舊、port 衝突 |

## Agent Coding

| # | 功能 | 現況 | 提案 |
|---|---|---|---|
| 37 | 計畫先行關卡 | Issue 任務由 agent 直接寫 code、push、開 MR；方向錯了要等 MR 出來才發現，白花 token | 規則或任務可要求「先交計畫」：MCP tool `submit_plan` 把計畫 (要改的檔案、步驟、風險) 送進核准 (收件匣，功能 21)，核准前 `push`、`create_mr` 一律拒絕；使用者可退回並附意見，agent 依意見修改計畫 |
| 38 | MR 衝突、落後 → 後續任務 | bot 開的 MR 之後與目標分支衝突或落後時，沒有人處理，要人自己發現。pipeline 失敗的部分已列在 `docs/roadmap.md`「CI 回饋」，這裡只留衝突與落後 | oberon 輪詢 bot 開的 MR 的 `detailed_merge_status`；變成衝突或需要 rebase 時建立後續任務給原 Agent；依 `gitlab.allow.push`、`force_push` 決定能否自行處理，否則請人接手 |

## Agent Review

| # | 功能 | 現況 | 提案 |
|---|---|---|---|
| 39 | 依路徑的 review 重點 | 每個 MR 都用同一份 Agent 指示；migration、權限、CI 設定等需要特別檢查的路徑，只能寫在 CLAUDE.md 讓 agent 自己判斷 | 專案層級的對應表 (`path glob → 檢查重點`，存在 core、由使用者設定，不讀 repo 內的檔案)；checkout 時把命中的重點寫進 CONTEXT.md，`checklist_gen` 為命中的檔案加上對應的檢查項目 |
| 40 | MR 風險分級與分派 | 所有 MR 一視同仁：改 README 與改登入流程用同一個 Agent、同樣的時限 | 以 diff 計算風險 (檔案數與行數、命中敏感路徑、新增相依、權限與 CI 變更、bug 66 的二進位檔)；高風險時加 label、交給指定的 Agent (例：security) 或要求人工 review；Auto 規則可依風險等級比對 |

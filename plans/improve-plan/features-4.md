# 功能提案：第四批 (49 項，61～110)

基準：`feature/quirky-lovelace-fcndl0` (4a6c2fd)，2026-12-10。每項都以 grep 確認目前沒有對應的程式或文件，並排除功能 1～60 與 `docs/roadmap.md` 已列的項目 (例：CI 回饋與 `read_pipeline`、Slack 與 webhook、磁碟配額、多層 agent、PWA)。介面類的畫面問題見 [ux.md](ux.md)，這裡只列新功能，不另附圖。

84 (push 前的秘密掃描) 已移除：oberon 的 `push` 早已掃描秘密。

工作量：**S**＝1～2 天；**M**＝3～5 天；**L**＝1 週以上。

## 總表

| 分類 | 項目 | 數量 |
|---|---|---|
| 介面 (WebUI) | 61～72 | 12 |
| 運維 (CLI 與服務) | 73～83 | 11 |
| 安全 | 85～91 | 7 |
| Agent Coding | 92～101 | 10 |
| Agent Review | 102～110 | 9 |

## 介面 (WebUI)

| # | 功能 | 現況 | 提案 | 價值 | 工作量 |
|---|---|---|---|---|---|
| 61 | 任務的 tool 呼叫軌跡 | 任務詳情有事件時間軸，tool 呼叫要到稽核 Tool 分頁自己篩 | 任務詳情內嵌這個任務的 tool 呼叫 (時間、tool、結果)，可展開參數 | 高 | M |
| 62 | 附條件核准 | 核准只有核准或拒絕 | 核准時可附一句給 agent 的指示 (例：「核准，但 commit message 改英文」)，由 `approval_status` 帶回 | 高 | M |
| 63 | 每日摘要頁 | 總覽是即時狀態，沒有「昨天發生什麼」 | 每日摘要：完成、失敗、等待、被拒的網路與套件請求、用量；可選日期 | 中 | M |
| 64 | 任務看板 | 任務只有表格 | 依狀態分欄的看板 (佇列、執行中、等待、完成)，拖曳即重新排入或取消 (需確認) | 中 | M |
| 65 | Agent 比較 | Agent 頁只看單一 agent | 兩個以上 agent 的完成率、平均時間、失敗原因、用量並排 | 中 | S |
| 66 | Environment 差異比較 | Environment 只能逐一看 | 兩個 Environment 的網域、套件、容器設定 diff，可把一邊的項目複製到另一邊 | 中 | S |
| 67 | settings.toml 的變更歷史 | 主機稽核記每次變更的 key，看不出前後值 | 設定頁的「歷史」：每次變更的前後 diff (秘密遮蔽)、操作者、來源 (CLI、WebUI) | 中 | M |
| 68 | 多個 WebUI 帳號與唯讀角色 | 只有一個帳號 (`web.user`) | 多個帳號；角色分「管理」與「唯讀」(只能看，不能核准與改設定)；稽核記操作者 | 高 | L |
| 69 | WebUI 的二階段驗證 | 只有密碼 (失敗多次會延遲) | TOTP 或 passkey；在 `uran web` 設定，不需外部端點 | 中 | M |
| 70 | WebUI 的登入裝置清單 | 看不到哪些瀏覽器已登入 | 列出 session (裝置、IP、最後活動)，可登出其他裝置 | 中 | S |
| 71 | 稽核的書籤與註記 | 稽核紀錄只能看 | 對單筆稽核加星號與註記 (例：「已確認是正常行為」)，可依註記篩選 | 低 | S |
| 72 | 白名單清理報告 | 網域與套件白名單只增不減 | 列出 N 天沒用到的網域與套件 (依稽核)，可批次移除；CLI `uran network prune --unused 90d` 同步 | 中 | S |

## 運維 (CLI 與服務)

| # | 功能 | 現況 | 提案 | 價值 | 工作量 |
|---|---|---|---|---|---|
| 73 | `uran status --watch` | `uran status` 只印一次 | 每 2 秒刷新的終端機畫面：服務、agent、等待中的核准 | 中 | S |
| 74 | 設定變更的 dry-run | `uran config set` 直接存檔並重建 | `--dry-run` 印出前後差異與會重建的服務、受影響的 session | 高 | S |
| 75 | 暫停 Agent | 只能從 Auto 關閉或移除 agent | `uran agent pause <名稱>`：不接新任務、不影響進行中的 session；WebUI 同步 | 高 | S |
| 76 | 任務截止時間 | 任務沒有期限 | 任務可設 deadline；逾期前提醒，逾期未完成標紅並可自動交給其他 agent | 中 | M |
| 77 | Portia CA 到期提醒與輪替 | Portia 的 HTTPS 憑證由 rcgen 產生，WebUI 沒有到期資訊 | 系統頁顯示到期日，剩 30 天警示；`uran tls rotate` 重新產生並重建相關容器 | 中 | S |
| 78 | `uran gc` | 舊 image、停止的容器、過期 session 目錄要手動清 | 清除未使用的 uran image 與容器、過期的 session 與暫存；先列出再確認 (只限 uran 自己的資源) | 中 | S |
| 79 | Agent 範本 | Agent 設定、CLAUDE.md、Tool 權限要逐一設定 | 把一個 agent 存成範本 (不含秘密)，新增 agent 時套用；可匯出成檔案分享 | 中 | M |
| 80 | 版本相容性檢查 | core 升級後，舊的衛星 image 仍在跑 | 啟動時比對 core 與各衛星 image 的版本，不符時警示並提示重建 | 高 | S |
| 81 | Portia 快取用量與清除 | 看不到套件快取多大 | 系統頁顯示各生態系的快取大小，可清除單一套件或全部 | 低 | S |
| 82 | 服務的 log 搜尋 | `uran logs [-f] [服務]` 沒有時間範圍與關鍵字篩選 | 加 `--since`、`--grep`，多個服務依時間合併 | 中 | S |
| 83 | 週報匯出 | 沒有可分享的報告 | `uran report --week` 產生 Markdown：任務數、MR、review、被拒請求、用量 (純本機) | 低 | S |

## 安全

| # | 功能 | 現況 | 提案 | 價值 | 工作量 |
|---|---|---|---|---|---|
| 85 | 高風險核准的冷卻時間 | 核准立即生效 | 指定類型 (CI 設定、放寬白名單) 核准後等 N 分鐘才生效，期間可撤回 | 中 | M |
| 86 | 異常行為自動暫停 | 被拒的請求只記稽核 | 單一 agent 短時間內被拒超過門檻 (網路、套件、tool) 時自動暫停並通知 | 高 | M |
| 87 | egress 上傳量上限 | egress 只看網域 | 每個 session 的上傳位元組上限 (Squid `request_body_max_size` 與 log 統計)，超過時拒絕並通知 | 中 | M |
| 88 | 秘密的輪替提醒 | 秘密只記設定日期 | 超過 N 天 (可設定) 的秘密在設定頁與鈴鐺提醒輪替 | 中 | S |
| 89 | agent image 的 SBOM | 看不到 image 裡有哪些套件 | `uran build` 時產生 SBOM (image 內的套件清單與版本)，WebUI 可下載 | 中 | M |
| 90 | 稽核雜湊鏈 | 稽核是 append 的 JSONL，事後被改看不出來 | 每筆帶前一筆的 SHA-256；`uran audit verify` 檢查是否被竄改 | 中 | M |
| 91 | 核准的裝置紀錄 | 稽核記操作者，不記從哪裡核准 | 記錄 WebUI 核准的 IP 與 User-Agent 摘要，異常來源時提醒 | 低 | S |

## Agent Coding

| # | 功能 | 現況 | 提案 | 價值 | 工作量 |
|---|---|---|---|---|---|
| 92 | 同一 repo 多任務以 worktree 隔離 | 同一 repo 的任務共用工作目錄 | 每個任務一個 git worktree，可並行；完成後清除 | 高 | L |
| 93 | session 交接筆記 | 換 session 或 `transfer_task` 時，接手者從頭讀 | session 結束時寫交接筆記 (做了什麼、卡在哪、下一步)，接手時自動提供 | 高 | M |
| 94 | commit message 規則檢查 | push 不檢查 commit message | 每個專案可設規則 (例：Conventional Commits、issue 編號)，push 前檢查，不符時回錯給 agent | 中 | S |
| 95 | 分支命名規則 | 分支名稱由 agent 自訂 | 每個專案的分支 pattern，push 前檢查 | 中 | S |
| 96 | 大型變更拆分提醒 | 大 MR 照樣建立 | diff 超過門檻行數時，`create_mr` 回提醒，請 agent 說明或拆分 | 中 | S |
| 97 | MR 描述範本 | `create_mr` 的描述由 agent 自寫 | 讀專案的 `.gitlab/merge_request_templates/`，建立 MR 時套用並檢查必填段落 | 中 | S |
| 98 | 相依更新任務 | 沒有定期檢查過期套件 | 每週對指定 repo 檢查過期與有漏洞的套件 (經 Portia)，建立更新任務 | 中 | M |
| 99 | 專案知識庫 | 每個任務從頭摸索專案慣例 | 每個 repo 一份 agent 筆記 (建置指令、慣例、陷阱)，跨任務累積，人可編輯 | 高 | M |
| 100 | Issue 分類 (triage) | Issue 任務只有「處理」 | 新 Issue 由 agent 建議標籤、優先度、預估工作量，經核准後寫回 | 中 | M |
| 101 | 測試影響分析 | agent 自己決定跑哪些測試 | 依變更的檔案列出受影響的測試 (依 import 關係)，提供給 agent | 中 | L |

## Agent Review

| # | 功能 | 現況 | 提案 | 價值 | 工作量 |
|---|---|---|---|---|---|
| 102 | CODEOWNERS 感知 | review 不讀 CODEOWNERS | review 時標出每個檔案的 owner；涉及多個 owner 時在摘要列出 | 中 | S |
| 103 | 交叉 review | 一個 MR 由一個 agent review | 指定兩個 agent 各自 review，合併意見並標出分歧，由人決定 | 中 | M |
| 104 | 測試覆蓋差異 | `read_reports` 讀整體 coverage | 標出新增或修改的程式碼中沒有被測試覆蓋的行 | 高 | M |
| 105 | 相依與授權變更檢查 | lock 檔變更與其他檔案一起 review | lock 檔變更時列出新增、升級的套件與授權，與 `deny.toml` 類的政策比對 | 高 | M |
| 106 | 每專案的 review 標準 | review 標準在 agent 的 CLAUDE.md | 專案層級的 review rubric (必查項目、嚴重度定義)，review 時載入 | 中 | S |
| 107 | review 留言的長度與語氣設定 | 由 agent 自行決定 | 每專案設定：精簡或詳細、是否附修正建議、語言 | 低 | S |
| 108 | MR 複雜度指標 | review 開始時沒有規模資訊 | review 前提供變更行數、檔案數、涉及的模組、循環複雜度變化 | 中 | M |
| 109 | review 自我檢查 | review 送出前沒有檢查 | 送出前檢查：每個 blocking 留言都有具體位置、沒有重複留言、沒有對已刪除的行留言 | 中 | S |
| 110 | 作者回覆的追蹤摘要 | 作者回覆後，agent 要重讀所有討論 | 下次 review 時提供「上次留言 → 作者回覆 → 目前程式」的對照 (與功能 23 的統計不同，這是給 agent 的輸入) | 高 | M |

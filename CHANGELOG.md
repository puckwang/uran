# Changelog

本專案的所有重要變更都記錄在此檔案。

格式參考 [Keep a Changelog](https://keepachangelog.com/zh-TW/1.1.0/)，
版本號遵循 [Semantic Versioning](https://semver.org/lang/zh-TW/)。

## [Unreleased]

### Added
- 新增 WebUI「對話」：對 Agent 下指令、即時看輸出、接續下一句、回答權限詢問 (10 分鐘沒回答視為拒絕；Auto 與不受信任的任務不詢問)、每個回合的時限 `web.chat_minutes` (預設 300 分鐘，等回答權限詢問的時間不計入)、看 repo 的 diff；新對話與 Claude 網頁版相同 (直接輸入第一句、Enter 送出)，以頭像顏色區分 Agent；任務面板可「立即開始」，不必先開 Auto；`uran chat list|show|stop`
- Auto 的每次執行成為可接續的對話，結束後可在 WebUI 追問
- WebUI 新增私有套件 registry 的管理、刪除 agent 登記的 repo (Agent 頁)、在待處理套用等待確認的設定遷移
- 新增 GitHub Release 的第三方授權聲明 `THIRD-PARTY-LICENSES`：列出 uran binary 靜態連結的 Rust crate 與其授權全文，放在 `uran-macos-arm64.tar.gz` 內，也單獨上傳
- 新增 Agent 的 permission mode `[agents.<名稱>] permission_mode` (`default`、`acceptEdits`、`plan`、`auto`、`dontAsk`)，session 與 Auto 都適用；`uran agent <名稱> --permission-mode`，WebUI 的 Agent 頁可改
- 新增 GitLab 留言的前綴與後綴 `gitlab.comment_prefix`、`gitlab.comment_suffix` (`{agent}` 換成 Agent 名稱)，加在 agent 的留言與回覆、送出審查的總結與 MR 描述；WebUI「設定 → GitLab」可改
- 新增 WebUI 檔案編輯區 (CLAUDE.md、settings.json、Tool 權限、Status line) 的 Toolbar：「格式整理」(Markdown、JSON) 與「放大」(全畫面編輯，右上角縮小)
- 新增 WebUI「設定 → 資料庫」的轉送到主機 (暫時或永久，預設關閉)；永久的存在 `db.forward`，停用 db 時一併移除
- WebUI 由 MR 或 Issue 建立任務時，專案欄可貼上網址，自動填入類型、專案與 iid (只接受 `gitlab.url` 之下的網址)
- 新增 Claude 訂閱 (OAuth) 的觸發者限制：GitLab 的信任的使用者 (三個名單合起來，不含 bot) 多於一人時，不建立、不接手 GitLab 任務，Auto 也不啟動，`--yes` 與核准都不能繞過；接手前重新確認觸發者仍在名單，不在的取消並說明原因；以 API key (`anthropic-api-key`) 執行時，多人的 GitLab 任務只由 Auto 執行，且容器要有 key
- 新增條款風險的警告：WebUI 鈴鐺、設定 → GitLab 的信任的使用者、Auto 頁，以及 `uran start`、`uran status`、`uran auto start`；WebUI 儲存設定與 `uran config set|unset`、`uran secret unset` 會造成停止時先警告
- 新增待處理項目「需要 uran start」：執行中的 core daemon 讀入的 GitLab、WebUI 設定或秘密與現在的不同時列出
- 新增 `gitlab.mr.comment_draft` (預設關閉)：agent 在 MR 上的留言存成 bot 的 draft note，由你在 WebUI 任務面板檢視、全部送出或逐則刪除 (都先確認、寫稽核)；Issue 不受影響
- 新增 MCP tool `propose_reply`：agent 提出 GitLab 回覆，由你在 WebUI 預覽 (markdown，不顯示 HTML 與圖片、只有 https 連結)、可編輯後核准，daemon 再以核准的內容發出；稽核記原文與發出內容的 SHA-256
- 新增 `read_threads` 的 `note_offset`，可讀過長 thread 的其餘留言；行內留言可帶 `sha`，指定審查時的 commit
- 新增 Auto 等待原因：oberon 未連線、Environment 被誘餌檔鎖住、permission mode 為 `plan` (Auto 不把任務交給 `plan` 的 Agent，設定與開啟時警告)
- WebUI 新增斷線提示、登入嘗試太多次時的倒數、複製鈕 (任務 ID、來源連結、重建指令)，以及分頁隱藏時的核准通知；listen 的 port 顯示程序名稱
- 新增 supervisor 的 `guide` 可指定 `task_id`，只給處理那個任務的 session
- WebUI 設定頁「待確認」可看到提議的值；自備的 WebUI 憑證快到期時列入待處理
- WebUI 任務的欄位排序 (ID、狀態、Agent、建立時間)，篩選寫進網址 (`#/tasks?status=&q=`)；核准可依到期、建立時間、狀態、Agent 排序，處理後的訊息附稽核連結；對話清單可依 Agent 篩選
- WebUI 失敗或取消的任務依失敗原因列出下一步：重新排入、交給其他 Agent (重新排入後由選的 Agent 立即開始)、看 log
- WebUI 總覽的 widget 標題旁顯示上次更新，停止自動更新時變灰；設定第一次載入顯示骨架、空的任務清單附「新增任務」；資料庫未啟用時停用轉送區；網路白名單輸入 `*.` 時提示改用「含子網域」
- WebUI 無障礙：篩選列為 search 地標、總覽的列可念出操作方式、頁首念出權限詢問數、圖表的文字替代含時間範圍與合計，送出中只在按下的按鈕轉圈
- WebUI 的轉送可指定主機 port (預設同容器 port)：1024 以下的容器 port 也能暫時轉到其他主機 port；轉送的表格列出主機與容器 port
- WebUI 的 draft note 標示不是本任務建立的 (別的任務、已結束、來源不明)，可「只送出本任務的」，全部送出前列出它們；還沒送出的 draft 列在鈴鐺的待處理

### Changed
- Agent 的 `auto.concurrency` 只限制 Auto 自己開始的任務：`uran agent`、WebUI 的對話與任務的立即開始不計入，也不受限制 (原本互動 session 會佔 Auto 的名額)
- **不相容**：`uran logs auto` 只剩每次執行的開始與結束，agent 的輸出改在對話 (`uran chat show <id>` 或 WebUI)
- MCP 合併單一功能的 tool (44 → 35 個)：`todo_*` 改為 `todo {action}`、`checklist_*` 改為 `checklist {action}`、`list_projects`、`list_mrs`、`list_issues`、`list_branches`、`list_pipelines` 改為 `gitlab_list {kind}`；舊名稱不再可用，core 的核准、稽核與權限不變。自訂的 Claude Code 權限規則若寫了舊的 tool 名稱 (如 `mcp__uran__list_mrs`)，需改為 `mcp__uran__todo`、`mcp__uran__checklist`、`mcp__uran__gitlab_list`，否則不再生效
- `read_threads`、`read_issue`、`mr_versions` 的差異、`read_reports`、`search_code`、`checklist` 的 `list` 改為分頁 (一次約 24 KiB，以 `offset` 與 `next_offset` 接續)：原本最多回傳約 512 KiB，超過 Claude Code 能讀的大小
- 精簡 agent 的規則 (`/etc/claude-code/CLAUDE.md`) 的 Task List 段落：各 tool 的用法改由 MCP tool 的說明提供，只保留安全規則，減少每個 session 開場的 context
- agent 讀檔、搜尋改用 Claude Code 的 Read、Grep、Glob (agent 規則)
- WebUI 存設定後，所有 `gitlab.*` 與 Secret 都提示需要 `uran start` 才生效；CLI 設 `gitlab-bot-token` 時也提示
- WebUI 的待處理從總覽的 widget 移到頂列的鈴鐺 (數量；有嚴重的為紅)，略過的項目可在清單下方還原
- WebUI Agent 頁的模型改為選單 (預設、opus、sonnet、haiku、其他)，與其他欄位一致
- WebUI 的 Auto 頁不再顯示「MR、Issue 不會交給 Auto」的提示 (開啟 Auto 的確認仍提醒)
- WebUI 表格內的說明 icon 與標題旁的 ⓘ 一致
- WebUI 處理序列的計時條改為原生 progress (螢幕閱讀器讀得到)、卡片標題為 heading；縮小版滑過或 focus 時展開完整標題
- WebUI 處理序列與完成序列的卡片重新排列：狀態一律在卡片頭右側 (完成序列含多久以前)、來源與時間併成一列、用量貼齊卡片底、執行中改稱「處理中」(與狀態列一致)；失敗的執行不再加紅框
- `docs/cli.md` 的 Remote Control 改為只限帳號擁有者本人，不要共用 Claude 帳號
- managed 設定一律禁用 `bypassPermissions` (`disableBypassPermissionsMode`)，含 `--edit-claude --no-ask`
- WebUI draft note 的「全部送出」只送出清單上看過的 (逐則送出，最多 20 則)，檢視後才新增的不送；超過 20 則時停用，先刪除或在 GitLab 上分批送出；中途失敗時顯示「已送出 n／N」與原因，提示重新載入，任務事件記 `drafts published n of N`
- `gitlab.mr.comment_draft` 開啟時，`review reviewed` 只送出自己那一則 (不設 Reviewed 狀態)，agent 同時新增的 draft 留給你
- 核准的回覆 (`propose_reply`) 逾時、GitLab 可能已套用或被拒絕時不再重試 (改為 denied 並記下原因)，避免重複貼出；確定沒送到 GitLab 時 (oberon 未連線或未初始化、限流、連不上 GitLab) 稍後重試
- `uran agent --edit-claude` 與 WebUI 的 Claude 設定：宣告了 hook 或 MCP server 的 plugin、skill 資料夾 (`commands/`、`agents/` 等為整個目錄) 內任何檔案的變更、hook 與 `settings.json` 引用的路徑 (`~/.claude/…`、`${CLAUDE_PLUGIN_ROOT}/…`)、`.md` 以外的任何檔案，都要輸入 `yes`
- **不相容**：`agent.memory` 需要單位 (k、m、g) 且至少 512m；`gitlab.comment_prefix`、`comment_suffix` 不可有 @mention、`&`、圖片，HTML 只限 sub、sup、b、i、em、strong、small、br。不符合時所有指令拒絕執行，需手動修改設定
- 依設定或名單略過的 To-Do (動作、觸發者、範圍等) 標為 done，不在 bot 的清單累積；之後改設定也不會再處理，需重新 @ bot
- 已核准的不受信任任務在排隊超過一天時不再過期 (仍綁定任務內容與 MR 的 HEAD)
- daemon 重啟時執行中的 Auto 任務送回佇列一次，不再一律標為 failed (「立即開始」的仍標為 failed)
- WebUI 的手機版 (390px)：導覽改為抽屜、篩選收成按鈕、稽核紀錄改為卡片並依日期分組、設定與稽核的分頁改為下拉、按鈕至少 44px、對話的清單與內容分開顯示
- WebUI 以中文顯示稽核的主機事件、uran 的 Tool、Auto 與任務的停止原因、core 的常見錯誤，原文放在 title 或「詳細」
- WebUI 的無障礙：跳到主要內容、對話框關閉後焦點回到原按鈕、狀態圓點另以形狀區分、提高次要文字的對比；已移除的 Agent 收合、Agent 設定的未儲存提示、轉送改為選單
- `uran web cert` 拒絕已過期的憑證，快到期時警告；本機 CA 的 WebUI 憑證到期前自動重簽，不需重啟
- 收緊 GitLab 設定 (關閉能力、加入排除、移除信任的人、關閉 GitLab、改回 internal 留言) 存檔後立即生效，已排入與進行中的任務也重新檢查；放寬與 `gitlab.url` 仍要 `uran start` (改 `gitlab.url` 後停止處理 GitLab 直到 `uran start`)
- 改 `agent.memory`、`cpus`、`git_user_*`、`db.enabled` 後，`uran start` 一併重啟 core daemon
- Agent 申請套件、轉送 port、產生 checklist 依請求來自的 Environment 判斷：不是 Agent 設定或它執行中 session 的 Environment 時拒絕
- guidance hook 在 tool 呼叫之後每個 session 最多每 30 秒查詢一次 (送出 prompt 時照常)，減少 tool 呼叫的延遲
- 有未看過的併入觸發時拒絕 `complete_task done`：`new_triggers` 改為 agent 上次 checkout 之後的數量
- push 時每個 commit 中 Git LFS 追蹤的檔案都必須是 LFS pointer (或空檔)；CONTEXT.md 提示 LFS 檔案只是 pointer
- **不相容**：WebUI 的 `GET /api/tasks` 必須帶 `q`，`POST /api/agents/file` 必須帶 `base` (開頁後檔案被改過時拒絕)；titania 與 core 需同版
- 改善 WebUI：稽核分頁移到上方且摘要可點；Agent、Environment、GitLab 設定加區段導覽；設定顯示變更數、離開前確認，唯讀值改為純文字
- WebUI 表單即時檢查記憶體、CPU、名稱與 JSON；輸入框加長度上限；刪除 Agent、Environment 要輸入名稱確認
- WebUI 白名單與 Mirror 可排序、私有 registry 依生態系分組；核准篩選寫進網址並依任務分組；待辦可篩選；總覽序列可只看一個 Agent；對話顯示執行中的 tool 與經過時間
- WebUI 的清單時間統一：24 小時內為相對時間 (`3 分前`)，其他為日期，完整時間在 title；頁首顯示目前頁名
- WebUI 的核准類型以中文名稱與類型 icon 顯示 (含 GitLab 留言、審查大 MR、繼續任務鏈)，分頁列跟在卡片後面；總覽處理序列只有待核准的卡片也顯示任務標題，核准另起一行並標類型 icon
- WebUI 主機稽核的欄位名稱以中文顯示，不重複來源，「原文」展開 `key=value` 原文；Environment 卡片的 Agent 改為可點的 chip，未開始的轉送分為「等待容器」與「port 被占用」；手機的任務表格標題最多兩行，Agent 欄留在畫面內
- 網域白名單改變時 egress 改為重新載入 (SIGHUP)，不再重建而中斷所有 agent 的連線；確認不到新白名單生效時改為重建，重建也失敗時回報錯誤。全域白名單移到 `config/egress/_global.txt`
- WebUI 一次移除多個套件改為一個操作，只重建 portia 一次；`POST /api/settings/packages/remove` 的 body 改為 `{packages: [...]}`
- WebUI 停止 Environment 的轉送要帶 `environment`，只停止該 Environment 的轉送

### Removed
- agent image 移除 rtk：它以 PreToolUse hook 改寫每個 Bash 指令，需要 98 條 `rtk` 前綴的鏡像 deny 規則，建置時從 `github.com` 下載；實測省下的多為 `grep`、`cat`、`git diff` 等讀程式碼的輸出，壓縮可能讓 review 漏看

### Fixed
- WebUI 的訂閱配額在只用對話或 Auto (沒有開 `uran agent`) 時也會更新：改讀回合輸出的 `rate_limit_event` (headless 的 Claude Code 不執行 statusLine)
- 修正 GitLab 留言的清洗把清單或引用內的程式碼區塊 (縮排的圍欄) 當成最上層，之後的行原樣保留 (GitLab 可能當成一般文字，漏掉 mention 與圖片的清洗)：清單、引用 (含 `>>>`)、footnote 定義或 description list 出現後的圍欄一律不追蹤，每個圍欄字元前加 `\` 跳脫，內容照一般文字清洗；tab 縮排的圍欄同樣處理
- 修正 WebUI 回覆審查在原文不是 NFC 或含 CRLF 時，沒有修改也被當成編輯
- 修正終端機核准回覆 (`uran approval approve`) 時可能發出 WebUI 未完成的編輯：改為發出原提案；WebUI 的編輯與核准一起寫入
- 修正每回合 token 的用量回報在重疊觸發時重複計算
- 修正 GitLab API 的重試可能超過 core 的留言逾時：留言、送出審查、送出 draft 等寫入的操作內所有 API 呼叫合計最多 45 秒；送出 draft 遇到 5xx 不再自動重試 (可能已送出)
- 修正 GitLab 留言的清洗漏掉引用 (`>`) 與清單內的 code fence：改為也移除 info string (例如 `plantuml`、`kroki`)，避免被 GitLab 當成圖表渲染；判斷不了的內容照一般文字清洗
- 修正被誘餌鎖住的 Environment 可以改名或刪除而略過 `uran decoy ack` 的確認：改為拒絕；新增或改成留有舊誘餌鎖的名稱也拒絕
- 修正刪除 Environment 少了改名有的檢查 (待核准的套件、轉送，Agent 正在修改 Claude 設定)，且未刪除 `~/.uran/environments/<名稱>/` 與 WebUI 的暫時轉送：之後同名的 Environment 會繼承舊的 CLAUDE.md 與 settings.json
- 修正轉送只連容器內的 `127.0.0.1`：只聽 `::1` 的 dev server (Node 17 以上的 Vite 等) 改連 `[::1]`
- 修正 WebUI 的暫時轉送還在時，Environment 仍會在 `idle_minutes` 後被停止
- 修正 `uran agent --edit-claude` 新增 plugin 的 `hooks/hooks.json`、`.mcp.json`、`plugin.json` 的 `hooks`／`mcpServers`、frontmatter 的 `hooks` 時只要輸入 `y`：改與 `uran claude add` 相同的判定，要輸入 `yes`
- 修正 review checklist 漏掉還沒 `git add` 的新檔案，與沒有 hunk 的二進位檔、只改權限的檔案、空檔
- 修正 `uran package learn` 的審查清單中，PyPI、NuGet 只差大小寫或分隔字元的同一個套件出現兩筆
- 修正打開 WebUI 的 Agent 頁就會啟動 (或重建) Environment 的容器，Environment 被誘餌鎖住時整頁讀取失敗
- 修正 `uran logs` 無法查看 default 以外 Environment 的 agent 容器：新增 `uran logs agent-env-<名稱>`，無參數時也包含
- 修正 WebUI 的設定提案在其他設定變更 (例如核准套件、寫出預設值) 後就作廢：改為只綁定該鍵提出時的有效值 (套用預設值後)
- 修正升級後 `tasks.db` 改 schema 前沒有備份：改先備份為 `tasks.db.bak-<版本>`；`settings.toml.bak-*` 與 `tasks.db.bak-*` 只留最新的 3 個
- WebUI 總覽按「立即更新」後整個按鈕持續旋轉
- WebUI 總覽頂端列的狀態左邊多出空白
- 等待中的任務超過 100 筆時，agent 的 `list_tasks` 看不到自己 claim 中的任務
- 任務取消或結束後，它等待中與已核准的核准仍可核准、使用 (例如核准後直接套用的套件、轉送)；已結束的核准改為保留 30 天
- CLI 與 WebUI 同時開關不同 Agent 的 Auto 時，後寫入的一方蓋掉前者
- Auto 取不到 MR 的 HEAD 而沒有建立核准時，等待原因仍顯示「等待使用者核准」
- `read_mr` 讀 `gitlab.exclude` 的專案時仍先請使用者核准，核准後才拒絕
- 帶核准的 `claim_task` 在核准剛好失效時回錯誤，任務卻已被 claim
- 任務被取消或轉移後，執行中的 Auto session 不會停止，要跑到 `task_minutes`
- done 的 todo 算進每個 Agent 200 筆的上限且永不清理，長期使用後無法新增
- Agent 改名後提問、用量與 Auto 紀錄仍是舊名
- `ask_human` 的任務在 Auto 歷程顯示「等待使用者核准」，改為等待回答
- `list_tasks` 列出 claim 時需要核准的等待中任務 (不符合自己的 Auto 規則)
- `uran logs -f` 遇到輪替時，漏掉舊檔在輪替前最後寫入的內容
- 使用者拒絕不受信任任務的無人值守執行後，Auto 每 10 秒重新建立核准
- 轉移任務後仍是對方 claim 中，對方沒有 session 時沒人會接手；改為回到等待中並指定給對方
- 很晚才核准時，agent 剩下的使用時間不足；核准後的有效期改為從核准時起算 24 小時
- WebUI 任務詳情只顯示最舊的 500 筆事件；改為最新的 500 筆，並標示省略的筆數
- 刪除 Agent 後，它等待中與已核准的核准仍可核准、使用，同名重建的 Agent 也能用掉
- WebUI 的核准頁、任務頁 (含任務面板的事件) 不會即時更新，CLI 或其他分頁處理過、已到期的核准仍留在畫面上
- WebUI 鈴鐺沒有列出 agent 等待回答的提問；現在列出數量，「回答」開最早提問的任務
- WebUI 開啟任務面板時，清單中不受信任任務的 `untrusted` 標記被隱藏
- WebUI 部分說明以段落顯示 (已移除的 Agent、任務面板的按鈕、Environment 的刪除限制、待辦)，改放在說明 icon
- WebUI Auto 頁的等待原因顯示 core 的英文字串，改為中文 (不認得的照原文)
- WebUI 訂閱配額的重置時間已過、agent 沒有再回報時仍顯示舊的用量並列入鈴鐺，改為視為未知
- WebUI Environment 繼承全域時清單仍可輸入，存檔後不生效；改為停用
- WebUI Environment 改為「一直執行」後，停用的閒置分鐘數仍被檢查而無法儲存；停用的輸入框外觀改為看得出不能編輯
- WebUI 任務的取消 (批次與「釋放任務」) 沒有確認；批次中途失敗時不說已完成幾個
- WebUI 核准頁的「已處理」依到期時間排序，最新的在最後一頁；改為新的在前
- WebUI 的 session 在主機睡眠時不計時 (闔上筆電一整晚，隔天仍有效)；改以 wall clock 計時，時鐘倒退時失效
- 訂閱配額與每回合 token 送給 miranda 失敗時仍記為已送，之後不再重送 (WebUI 的配額停在舊值、token 遺失)
- 修正留言的 mention 白名單可被 `@<允許的名稱>/<子群組>` 或反斜線跳脫 (`@alice\/sub`) 繞過，通知子群組全體
- 修正行內程式碼 (`` `Vec<u8>` ``、`` `&mut self` ``、`` `@Override` ``) 在留言中被跳脫而顯示錯誤；段落有未配對的反引號、`$` (數學)、`[[` 或連結語法時，配對可能與 GitLab 不同，仍照一般文字清洗
- 修正 GitLab 限流 (429) 或暫時錯誤 (502～504) 時 oberon 的 API 呼叫直接失敗：依 `Retry-After` 有限次重試，錯誤訊息標示可否重試
- 修正行上留言在改名的檔案與未變更的行失敗或錨點錯誤：補上舊路徑與兩側的行號
- 修正 `create_mr` 在 bot 已有同一分支的 MR 時收到 HTTP 409：改為回傳既有的 MR
- 修正專案 (含上層群組) 的 label 超過 500 個時，`issue_update` 誤判 label 不存在、`create_mr` 不加 `uran-agent`
- 修正 To-Do 觸發 (被指派、被 @) 的機密 Issue 仍建立任務、checkout 時必定失敗
- 修正 label 觸發的一個群組或專案回 403、5xx 時整輪中止，其他範圍延後
- 修正 label 觸發快取專案路徑：專案改名或移到排除的群組後仍依舊路徑判斷範圍
- 修正 oberon 的記憶超過上限時一併清掉 label 觸發的每小時上限與等待中的 commit，上限被繞過、已等過的 MR 要重新等
- 修正 miranda 逾時後 agent 重試會重複留言、開 MR 或 push：30 分鐘內相同的留言與開 MR 回傳上次的結果，push 遇到遠端已是同一個 commit 時回報已是最新
- 修正曾處理過不受信任任務的 WebUI 對話，之後的回合 (接著開受信任的任務或送出下一句) 被當成受信任：改為一直視為不受信任
- 修正發出已核准的回覆前不重查條款限制與觸發者；daemon 在發送途中結束時記為 `reply_failed`，不重試
- 修正套件、轉送、轉移的核准套用失敗時直接失效：保持核准，由 daemon 每 30 秒重試；不能套用的改為拒絕
- 修正在 WebUI 開對話讓同一個 Environment 執行中的 Auto 失去 Auto 身分
- 修正 daemon 重啟時停掉剛開始的回合，以及 agent 自己含 `uran chat ` 字樣的指令
- 修正把完成的 todo 改回未完成時不受 200 筆上限限制
- 修正 WebUI 新增私有上游失敗時，被覆寫的同名秘密沒有還原
- 修正對話的事件檔到達 16 MiB 後回合繼續執行卻不記錄輸出：改為停止回合並寫明原因
- 修正 30 天沒有活動的對話一關閉就被刪除，以及對話總量超過 2 GiB 時只刪已結束的對話
- 修正 Environment 改名後它的對話不能接續；第一回合在建立 session 前失敗時之後的回合都 resume 失敗
- 修正對話清單與 Auto 的等待中超過上限時沒有提示；變更分頁的 diff 超過 2 MiB 時整個失敗
- 修正常駐的 daemon 跨過夏令時間切換後時間差一小時
- 修正狀態 label 可能停在舊狀態、固定通知被誤判為重複而不發出
- 修正短 SHA 的網址無法加入 Claude 設定；`read_mr` 以 id 與路徑各問一次就要核准兩次
- 修正 push 的秘密掃描超過 64 MB 就失敗：改為串流掃描，合計上限 4 GiB
- 修正 mirror 無限累積 MR ref 與 loose object；mirror 頁在大 mirror 上卡住
- 修正 `gitlab_list` 的 `kind: projects` 列出範圍外的專案；條款判斷誤算沒有開啟的類型的名單
- 修正 WebUI 轉送停止或到期後長連線不中斷、無法立即重開同一個 port
- 修正 Portia 的私有上游以解析到本機或 metadata 位址的 DNS 名稱設定時可以連線
- 修正當機、重開機後殘留的鎖檔或 session 紀錄讓 `uran start`、`stop`、`down` 卡住：全域鎖改用 flock，session 比對程序的開始時間 (升級前先 `uran down`：舊版的鎖與新版不互斥；退回舊版時刪除 `~/.uran/state/uran.lock`)
- 修正改 `agent.*` 的容器設定後，Auto 以舊設定重建 agent 容器
- 修正把 Agent 移到其他 Environment 後，舊 session 的申請套用到新的 Environment
- 修正 review checklist 在目標分支前進後列出別人的變更 (改以 merge-base 比較)
- 修正 Auto 對排隊期間已合併或關閉的 MR、Issue 仍開 session
- 修正 push 後總覽仍顯示未推送、agent 的 `git fetch origin` 拿不到剛推的分支
- 修正 WebUI 任務清單只篩選最新 200 筆、無法開啟較舊的任務
- 修正 WebUI 編輯 Agent 的檔案時可能蓋掉 Agent 剛寫入的內容
- 修正慢的操作 (Claude 設定、marketplace、稽核) 可能佔滿 WebUI 所有連線名額
- 修正沒有預設 agent 容器時系統頁沒有主機統計；RAM 上限改依各 Environment 計算
- 修正格式整理把 `-0` 改成 `0`、破壞清單內的程式碼區塊
- 改善長對話開啟後的捲動與即時更新的重新連線

## [0.2.0] - 2026-12-09

### Added
- 新增誘餌檔：agent 容器內建立看起來像秘密的檔案並監看，被碰到時寫稽核、停止並鎖住整個 Environment，以 `uran decoy ack` 或 WebUI 解除 (`agent.decoys`，預設開啟)；位置以 `agent.decoy_locations` 選擇 (`system` 系統路徑、`home` agent home 的 `~/.ssh` 等、`root` `/root`，預設全部)
- 新增 Claude 訂閱配額 (5 小時、每週與重置時間)：managed statusLine 回報，WebUI 總覽的頂端列顯示，用到 80% 以上時列入待處理
- 新增 `agent.audit_source` (`otel`、`hook`)：組織的 Claude Code 設定以自己的 OTel 變數蓋掉 uran 的時候，稽核 (Tool、Prompt、deny 規則與使用者拒絕的操作) 改由 hook 送出；WebUI「設定 → Agent」也可切換
- 新增 session 的 `--settings` 備援：managed 設定的 deny、ask 規則、hook 與 statusLine 一併帶入，組織的 server-managed settings 使 uran 的 managed 設定檔被略過時仍生效
- 新增 WebUI「設定 → Claude → Status line」：編輯所有 Agent 共用的狀態列腳本 (`~/.uran/claude/hooks/statusline.sh`，儲存前確認，清空即恢復預設)；`settings.json` 沒有自己的 `statusLine` 時由它輸出
- 新增 Agent 的模型設定 `[agents.<名稱>] model`，session 與 Auto 以 `--model` 帶入；`uran agent <名稱> --model`
- 新增 supervisor：`[agents.<名稱>] supervises` (最多兩層)，以 MCP 的 `supervise_status` 觀察、`guide` 給建議，建議由被監督 Agent 的 hook 交給 claude；`uran agent <名稱> --supervise`
- 新增 WebUI 的 Supervisor 與模型設定：Agent 頁可改模型、勾選監督的 Agent 或它的 Supervisor (新增監督關係前確認)；Agent 列表可「新增 Supervisor」並分派 Agent，卡片標示 Supervisor
- 新增 review checklist 的 MCP tool：`checklist_gen` 由 `git diff <基準>` 產生 (一個 hunk 一項)、`checklist_tag` 標記、`checklist_list` 以 tag 或缺少的 tag 篩選
- 新增 `uran-sinks` 的 `net` 類別 (TCP／UDP、TLS、WebSocket、SMTP、DNS 等 http 以外的連線)、動態載入原生程式庫 (`ctypes`、`DllImport`、`LibraryImport`、`NativeLibrary.Load`，列在 `eval`) 與 Rust 規則 (`process`、`file`、新的 `memory` 類別)
- 新增 WebUI 自訂網域 `web.hostname` 與自備憑證 `uran web cert`，仍只監聽本機
- 新增 Agent 與 Environment 改名：`uran agent <名稱> --rename`、`uran env rename`，WebUI 的 Agent 頁與 Environment 頁也可改名 (只限閒置時)
- 新增從 GitHub 公開 repo 加入 skill、rule 與 plugin：`uran claude add github:<owner>/<repo>@<commit SHA>[/<路徑>]`，經一次性的 oberon-github 只連 `github.com`；新增種類 `--as plugin`，session 與 Auto 以 `--plugin-dir` 載入
- 新增 WebUI「設定 → Claude」的「Skill、Rule 與 Plugin」：列出 (含來源)、移除，從 `github:` 或範圍內的 `gitlab:` 新增，或以新的 commit SHA「換 commit」(先預覽檔案再確認；含 hook 或 MCP server 時顯示其內容並要輸入來源的 repo 名稱)
- 新增 `uran claude list` 顯示 `github:`、`gitlab:` 項目的來源
- 新增從範圍內的 GitLab 專案加入 skill、rule 與 plugin：`uran claude add gitlab:<專案>@<commit SHA>[/<路徑>]`，由 oberon 以 bot token 依 commit SHA 讀取，需要 `gitlab.allow.clone`
- 新增 `uran claude add` 直接貼 GitHub、範圍內 GitLab 的網址 (repo、`tree`、`blob`)，以及 `github:`、`gitlab:` 的 `:<分支或 tag>`：預覽前解析成 commit SHA，確認與記錄的都是它；`uran claude update` 以分支重新解析並更新
- 新增 plugin marketplace：`uran claude marketplace add|list|browse|remove` 登錄、瀏覽 `.claude-plugin/marketplace.json` (plugin、版本、有無新版本)，`uran claude add <plugin>@<marketplace>` 安裝、`uran claude update` 更新；WebUI「設定 → Claude」的「新增」接受網址與 marketplace，新增「Marketplace」卡片與「更新」
- 新增看板的「卡片最小寬度」設定，欄數依視窗自動計算
- 新增 `gitlab.extra_branch_prefixes`：bot 可以 push 多組分支前綴 (例：`fix/`)，force push 的預設 pattern 涵蓋每一組
- 新增 WebUI 任務面板的來源按鈕：`MR !<iid>`、`Issue #<iid>`、`Repo`，在 GitLab 開啟
- 新增 MR、Issue 的 To-Do 觸發各自開關：`gitlab.mr.triggers` (`reviewer`、`mention`)、`gitlab.issue.triggers` (`assignee`、`mention`)
- 新增由既有的 Issue 建立任務：`uran task add --issue <專案>#<iid>`；`--mr`、`--issue` 可不指定 Agent (由 Auto 的規則挑選)；WebUI 任務頁「由 MR 或 Issue 建立」
- 新增 agent 的提問與請人接手：MCP 的 `ask_human` (任務回到佇列並保留，使用者以 `uran task answer` 或 WebUI 回答後重新排隊給同一個 agent) 與 `request_human_takeover` (任務標為失敗並寫明原因)；`uran task questions`
- 新增 GitLab 清單的 MCP tool：`list_projects`、`list_mrs`、`list_issues`、`list_branches`、`list_pipelines` (只限範圍內、不含機密 Issue，結果標示為不可信)
- 新增 `comment_on`：對範圍內任一 MR 或 Issue 留言 (不需 claim)，`gitlab.comment_any` 為 `deny`、`ask` (預設，需要 `uran approval approve`，核准時顯示整則留言，最多 1500 字元)、`allow`
- 新增 review 用的 GitLab tool：`read_threads`、`resolve_thread` (只限 bot 開的 thread，需要 `gitlab.allow.comment`)、`mr_versions`、`read_issue`、`read_reports` (test report 與 coverage)、`search_code`，結果標示為不可信

### Changed
- WebUI 的錯誤訊息與成功訊息統一為右上角的浮動卡片 (錯誤不自動消失、超過 3 行收合可展開、對話框開啟時在對話框之上)；對話框內的表單錯誤仍在對話框內
- WebUI 的預設網址改為 `https://uran.localhost:1781`：`web.hostname` 可設 `<名稱>.localhost` 並沿用本機 CA，不需要自備憑證與 `/etc/hosts`；session cookie 不再送給其他 localhost 伺服器 (例如 `uran forward` 的頁面)；`web.hostname = "localhost"` 且沒有自備憑證的設定自動遷移為 `uran.localhost`
- WebUI 的說明文字改放在 ⓘ (滑過或 focus 顯示)：Agent 頁、Environment 頁、Auto 的分派順序、設定 → Claude 與 Environment 的 Claude 設定不再顯示說明段落
- 改為分段分頁讀取 `read_mr`：`section` (`overview` 描述與檔案清單、`discussions`、`diff`)、`path` (只讀一個檔案)，一頁約 24 KiB，以 `next` 接續；大型 MR 不再因結果太大而讀不到
- WebUI 的總覽與看板合併為可自訂的總覽：4 欄格線的 widget (待處理、處理序列、完成序列、系統、任務、安全事件、Agent、Repo、Review 進度、Supervisor、GitLab、網路、Logs 等)，可拖拉排序、調大小、隱藏，存在瀏覽器；頂端列固定顯示狀態、配額、時間範圍 (1 小時、24 小時、7 天)；細節在右側的側邊欄開啟 (可放大到視窗的 50%)；導覽移除「看板」，舊的 `#/board` 轉到總覽
- WebUI 總覽的系統改為 CPU、RAM、HDD、Swap 的堆疊長條 (依 Agent、Environment 容器本身、其他容器、系統分色) 與依 Environment 分組的表格，滑過看趨勢；新增主機磁碟用量與整台的 CPU、可用 RAM；WebUI 啟用時 daemon 每分鐘取樣系統用量 (`state/trend/`，保留 8 天)
- WebUI 總覽的系統顯示各 Agent 的 Swap (容器的 swap 改讀 cgroup)、所有 Environment 的 Agent 用量，workspace 在另一個磁碟時分開顯示；趨勢與長條同為整台的用量
- WebUI 總覽：頂端列的狀態在側邊欄列出任務 (已完成、已失敗為時間範圍內)；側邊欄改為浮層並可返回；清單的列都可在側邊欄看詳細；待處理加入 review checklist 提醒、可還原略過的項目；GitLab 顯示操作的中文名稱、編號與失敗原因；安全事件標示停止失敗；Logs 的等級判斷改進並加入 agent 服務；處理序列與完成序列的齒輪可選等待中與其餘的顯示方式
- WebUI 總覽的 Repo 顯示 agent repo 的狀態 (未提交的變更、未推送的 commit 數、推送狀態) 與大小 (只在主機上讀 `.git`，不執行 git)；Logs 可看全部服務；待處理顯示發生的時間；清單的列可在側邊欄看詳細；新增 Portia 套件 widget (預設隱藏)
- WebUI 左側導覽的系統與設定移到最下方 (設定在最下面)
- 變更 MR 的 `CONTEXT.md` 與 agent 規則：review 前執行 `uran-sinks --diff`，逐筆判定寫進 `FINDINGS.md`；提示 Claude Code 內建 `/code-review`、`/security-review` 的用法 (`origin/HEAD` 指向目標分支)
- 變更 push 的秘密掃描：除了最終差異，也逐一掃描每個 commit 的差異、訊息與作者、committer
- 變更處理序列與完成序列 (原看板)：點任務在右側開任務面板 (`#/?task=<id>`)；完成序列改為卡片 (最多 12 張)；卡片顯示來源與 GitLab 連結、開始與剩餘時間、最新動作、結果摘要與用量
- 變更 WebUI 的 Agent 列表只列設定內的 Agent，已移除的名稱只在仍有 session、claim 中任務或待核准時標「已移除」出現
- 變更 Environment 頁的轉送說明改為每張卡片「轉送」標題旁的 ⓘ 提示
- 變更 `uran claude add` 加入含 hook 或 MCP server 的內容時要完整輸入來源的 repo (例 `acme/kit`，本機路徑為 `yes`)；`~/.uran/claude/` 的檔案上限由 256 改為 1024
- 變更 agent 自己執行 `claude plugin`、修改 `~/.claude/plugins/` 由詢問改為拒絕
- 變更新 Agent 的預設 Tool 權限：允許 `Bash`、`Read`、`Edit`、`Write`、`NotebookEdit`、`Glob`、`Grep`、`Skill`、`Agent`、`LSP` 與 `mcp__uran` (Auto 的 `claude -p` 無法回答權限詢問；仍受 managed-settings 的 deny、ask 與沙箱限制)，既有的 Agent 不變
- 變更 WebUI 的數值提示改為共用的浮層 (限制在視窗內)、下拉選單改為固定定位，不再讓對話框與 widget 出現卷軸
- 變更 WebUI 的自動更新改為 SSE 推送 (每個分頁一條 `POST /api/stream`)：titania 替所有分頁共用每份資料，每 3 秒 (待核准、待處理、任務、todo) 或 10 秒 (其他) 向 core 取一次、內容改變才推送，寫入後立即重取；移除「設定 → WebUI」的「自動重新整理」(`uran.refreshSeconds`)

### Fixed
- 修正 macOS 上 agent 容器讀不到 managed-settings (每個 `uran` 指令都換掉檔案，virtiofs 的單檔掛載因此失效)，造成 tool 紀錄、supervisor 建議、配額沒有回報，deny 與 ask 規則也沒有生效：改為原地覆寫，開 session 前在容器內比對 managed 設定，不符時重建或拒絕
- 修正 WebUI 有時出現 `the core daemon is busy; try again`：titania 送往 core 的請求同時最多 8 個，其他排隊；titania 逾時不釋放名額，core 在送出回覆前釋放名額
- 修正 `~/.uran/claude/` 內的 macOS Finder 檔案 (`.DS_Store`、`._*`) 使 `uran claude` 與啟動失敗 (`must be UTF-8 text`)：一般檔案略過，同名的 symlink 仍拒絕
- 修正 WebUI 總覽 GitLab widget 的長專案路徑撐出水平卷軸
- 修正 GitLab 任務的 checkout、`fetch_discussion` 讀取機密 Issue (例如任務建立後才改為機密)：一律拒絕

## [0.1.0] - 2026-12-06

### Added
- 新增 uran CLI 與沙箱執行環境：`uran start`、`down`、`agent` 一個指令啟動整個系統，agent 在 internal network、非 root、egress 白名單的容器內執行 Claude Code (PR #2)
- 新增設定類指令 `network`、`package` (含學習模式)、`secret`、`config`、`db`、`audit`、`logs`、`status`，設定一律經 CLI 修改並寫入稽核 (PR #2)
- 新增 core daemon 與 Task List，以及 agent 用的 MCP relay miranda (PR #2)
- 新增 GitLab connector oberon：MR review 與 Issue 轉為任務，代 agent clone、留言、push 與開 MR，高風險操作需 `uran approval` 核准 (PR #2)
- 新增 `uran forward`、`uran db forward`，在主機瀏覽器或資料庫工具存取 agent 的服務 (PR #2)
- 新增推送 `v*` tag 時自動發佈 macOS (Apple Silicon) binary，附 SHA-256 與 build provenance (PR #2)
- 新增 WebUI titania：本機 HTTPS 管理介面，含總覽、Agent、任務、核准、稽核與設定 (PR #3)
- 新增 Agent 的 todo、多個 MR 一起審查、Reviewed 狀態與唯讀 mirror (PR #5)
- 新增私有 npm、NuGet registry 的上游設定 `uran package upstream` (PR #5)
- 新增 WebUI 的系統頁、資源用量、學習模式、登入紀錄與全面稽核 (PR #5)
- 新增 Environment：同類任務的 Agent 共用容器、白名單與 Claude 設定 (PR #7)
- 新增以 Agent 為主體的 Auto：各自的開關、規則、並行數與執行紀錄，untrusted 任務先核准 (PR #7)
- 新增 GitLab 黑名單、`read_mr`、force push 與 `git reset --hard`、`git clean -fd` 的權限設定 (PR #7)
- 新增 WebUI 看板頁：狀態列、執行中與等待中的任務卡、最近完成，可就地核准與取消 (PR #9)
- 新增 MCP tool `request_approval`，agent 可請使用者同意或不同意 (PR #10)
- 新增 agent 的 LSP：`agent.lsp` 可開啟 TypeScript、Python、C#，WebUI 以勾選框設定
- 新增 agent 容器內的 `uran-sinks`，列出敏感呼叫與不安全設定給 review 的 agent 審查：eval、process、http client、檔案讀寫、deserialization、SQL 與 NoSQL、XSS、open redirect、XXE 與 XPath、LDAP、regex、prototype pollution、弱加密、關掉的安全檢查 (TLS、cookie、CORS、JWT 等)

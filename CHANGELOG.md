# Changelog

本專案的所有重要變更都記錄在此檔案。

格式參考 [Keep a Changelog](https://keepachangelog.com/zh-TW/1.1.0/)，
版本號遵循 [Semantic Versioning](https://semver.org/lang/zh-TW/)。

## [Unreleased]

### 升級注意
- **放寬**：Agent 原本只讀得到接手的 MR 最新 pipeline 失敗的 job log，現在預設讀得到範圍內 MR 所有 job 的 log。要維持只讀失敗的：`uran config set gitlab.read.job_logs failed`
- **放寬**：Agent 原本看不到 MR、Issue 裡的圖片，現在預設看得到信任的人貼的。圖片裡的秘密無法遮蔽。要關閉：`uran config set gitlab.read.images off`
- **放寬**：主對話一個回合代核准的筆數原本最多 5 筆，現在預設不限；設定是 5 的會自動改成不限。要上限的在 Agent 頁「代核准的條件」選
- **放寬**：每段對話每小時的喚醒預設由 12 次改為 60 次，Thread 停下來問時較少輪到你回答，但會多用 token；設定是 12 的會自動改成 60。在 Agent 頁「Thread 數量」調低
- GitLab 的 fine-grained token 要再加上：Group and project 分頁的 Markdown Upload (看圖片) 與 Merge Request 的 Merge (合併)。舊的說明也漏了 User、Global 分頁的權限，見 [docs/gitlab/README.md](docs/gitlab/README.md#建立-bot-token)
- **放寬**：設定跟著的 manager 可以寫入、加密、清除這台的 Secret、機密檔案與金鑰 (讀不到內容)
- 升級後第一次 `uran start` 會重建 agent 與 titania 的 image (多下載 Mermaid，約 26 MB)；`tasks.db` 有遷移，自動套用
- 使用自備憑證 (`uran web cert`) 的，要看 Artifact 時另外執行一次 `uran web trust`

### Added
- Artifact：Agent 把提案、報告、圖表做成頁面，在回覆放連結，點了在 Modal 看，右邊是同一段對話。見 [docs/web/artifacts.md](docs/web/artifacts.md)
    - 在頁面上留言、選 Agent 列的方案，和輸入框的文字一次送出；改前改後的圖可以拖曳對照
    - 左側導覽的「Artifacts」列出全部，等你選的也在「待辦」。對話中的 HTML 路徑也用它打開
    - 頁面可以帶同資料夾的 CSS、JS、圖片與別頁，合計 16 MiB，含 figdoc 產生的頁面；連結固定指向送出時的那一版
    - script 可以執行，但在另一個網域、不能連外，外部連結先問你。完整功能需要 Chrome 152 以上，其他瀏覽器只顯示靜態內容
    - 開關：`web.artifacts`、`web.artifact_comments` (都預設開啟)
- 專案網站：Agent 可以把容器內開發中的網站給你看 (`show_site`)，在同一個 Modal 操作、改網址、切換手機寬度，不必開轉送。Agent 讀得到你輸入的內容，只用測試帳號
- 瀏覽器畫面的標註可以直接點選頁面上的元素，每個標記可以各寫一句話，一起放進輸入框
- 頂列可以搜尋對話、任務、Agent、Artifacts、流程、環境、頁面與設定，在任何一頁按 ⌘K (Mac) 或 Ctrl+K 開啟。找標題與名稱，不找對話內文。在「設定 → WebUI」關閉 (`web.search`)。見 [docs/web/screens.md](docs/web/screens.md#搜尋)
- Agent 可以直接操作瀏覽器查資料 (`uran-browser`)：開網站、點選、輸入與讀內容，不必寫腳本。要先安裝 1.60 以上的 Playwright 元件，只連得到允許的網域。在 Agent 頁的「用瀏覽器查資料」關閉 (`agents.<名稱>.browse`)。見 [docs/web/chats.md](docs/web/chats.md#agent-用瀏覽器查資料)
    - 用的時候，對話裡出現「瀏覽器 Live」小卡片，有即時畫面與網址，點了在旁邊看大的；用完收成一行，列出開過的網址
    - 更新後會重新建置 agent image
- 瀏覽器畫面加上網址列，可以複製網址
- 左側清單列出用 Claude app 或 claude.ai/code 開的遠端對話，和其他對話一起依時間排，標題前有手機圖示，點了唯讀查看
- 內容掃描：Agent 使用工具前，先找要送出的內容裡有沒有你指定的文字，例如你的 Email 或電話。每條規則可選擋下、詢問，或執行並通知，也可以只給某些 Agent 或工具；支援 regex。在「設定 → 內容掃描」或以 `uran scan` 加規則，沒有規則時不檢查。執行時才組出來的內容找不到。見 [docs/security.md](docs/security.md#呼叫工具前的掃描)
- 找出 Agent 讀到的內容裡疑似給它的指示 (prompt injection)，例如網頁、Issue、檔案或 MCP Server 回覆中的「忽略先前的指示」。預設開啟並只通知：提醒 Agent 不要照做，寫在對話裡，不擋工作。七組規則可各自改成關閉、需核准或擋下，也能選檢查哪些來源，在「設定 → 內容掃描」。只認得常見的說法，換句話說就找不到。見 [docs/security.md](docs/security.md#工具結果的掃描)
    - 選「需核准」時，讀到疑似指示的對話之後 push、留言等對外的動作都要你核准，到你在對話按「解除」為止
- macOS 上，Agent 讀寫檔案更快。見 [docs/architecture.md](docs/architecture.md#檔案放在虛擬機)
    - npm、NuGet、pip、uv、Cargo 的套件快取改放虛擬機，macOS 預設開啟，第一次安裝會重新下載。以 `agent.vm_cache` 關閉，在「設定 → 自動清理」清空
    - 可以把一個 Agent 的整個資料夾搬進虛擬機：Agent 頁的「檔案放在」，或 `uran agent <名稱> --files vm`，用 `--files mac` 搬回。Finder 看不到裡面的檔案，刪除或重建虛擬機時會一起刪除
    - 虛擬機裡 push 救不回來的部分每天備份一次，留 7 份；`.gitignore` 排除的檔案 (例如 `.env`) 不備份。以 `backup.agent_files` 關閉
- Agent 可以申請套件學習模式：要裝的套件太多時，提出分鐘數與原因，你核准才開始計時，結束後由你勾選哪些加入白名單。期間所有 Agent 都能安裝任何套件，所以一律由你核准。在 Agent 頁的「申請學習模式」關閉。見 [docs/cli/policy.md](docs/cli/policy.md#學習模式)
- 把自我檢討整理到 `CLAUDE.md`：在 Agent 頁按「整理到 CLAUDE.md」，Agent 合併重複的內容，你看過差異、核准後才寫入，整理過的檢討同時移除。見 [docs/improve.md](docs/improve.md#整理到-claudemd)
    - 寫進 `CLAUDE.md` 後 Agent 自己就能改；一定要保留的留在檢討
    - 沿用「自我檢討」的開關 (`agents.<名稱>.retro`)
- Agent 從對話學流程：你常用同樣的步驟交代工作時，它會提議存成流程，你核准才會存。核准卡片列出步驟與根據的對話。見 [docs/web/flows.md](docs/web/flows.md#從對話學流程)
    - 每週最多回顧一次你最近 30 天說的話，累積 10 段新對話才做，會多用 token；你拒絕過的不再提
    - 只在流程開啟、Agent 開著指揮時有作用，預設開啟。在 Agent 頁的「從對話學流程」關閉 (`agents.<名稱>.learn_flows`)
- 自動清理快取與暫存檔，在「設定 → 自動清理」各自設定每幾天一次，0 為不清；也看得到上次釋放多少，並可立即清理。見 [docs/configuration.md](docs/configuration.md#cleanup)
    - 套件快取 (預設 30 天，滿 10 GB 才清)、建置 uran image 的快取 (30 天)、Agent 容器的暫存檔 (7 天沒用的)
    - macOS 的 Podman 另外每 7 天把虛擬機清出的空間還給 Mac (`fstrim`)
    - 更新後第一次啟動會重新建置所有 image
- 訊息的任何位置都能用 `/名稱` 指定 Skill，一則可以用好幾個，例如「改好後用 /simplify 整理」。認得的名稱會標出來。見 [docs/web/chats.md](docs/web/chats.md#-指令)
- 回覆對話中的某一則：訊息下方按「回覆」，Agent 會知道你在回哪一則；它一次回好幾則時也會標出來。以 `web.reply`、`web.agent_reply` 關閉，後者會多用一點 token。見 [docs/web/chats.md](docs/web/chats.md#回覆某一則)
- Agent 讀得到 MR pipeline 任何 job 的完整 log：成功的、執行中的、較舊的與 child pipeline 都可以，不必先接手任務。「設定 → MR、Issue」可以改成只給讀失敗的、不給讀，或排除某些 job。見 [docs/mcp-tools.md](docs/mcp-tools.md#gitlab)
- Agent 看得到 MR、Issue 描述與留言裡的圖片：文字中留下標記，需要時才讀。「設定 → MR、Issue」可選所有人貼的、信任的人貼的 (預設) 或不給讀，不給讀的會告訴 Agent 原因。需要 GitLab 17.4 以上。見 [docs/mcp-tools.md](docs/mcp-tools.md#gitlab)
- Agent 可以重跑 MR 失敗的 job 或觸發新的 pipeline，預設每次問你，在「設定 → 權限」改。手動 job、fork 與受保護分支的 MR 不行
- 盯 MR 可以在 pipeline 結束時喚醒主對話：`schedule` 的 `watch` 加上 `pipelines`，選失敗、成功或兩者。等待時不用 token；同一個 MR 連續失敗 3 次後停下來找你。允許的範圍在 `web.watch_pipelines` (預設 `all`)。見 [docs/web/schedules.md](docs/web/schedules.md#pipeline-結束)
- 加密存在硬碟的 Secret、機密檔案與私鑰：`uran encrypt on`，金鑰在 macOS 鑰匙圈，Linux 只在記憶體，另有復原碼。遠端的 Linux 主機由這台電腦解鎖 (`--host`)。交給容器的內容與對話不加密。見 [docs/encryption.md](docs/encryption.md)
- 在 manager 填一次 Secret、機密檔案或 registry 憑證，就能寫進選的主機；也可以到那台的頁面加入 SSH key。值只能寫入，存在各台。見 [docs/hosts.md](docs/hosts.md#secret-與金鑰)
    - **放寬**：「設定 → Secret」可以把 manager 已存的 token 直接同步到勾選的主機，不必再填一次；值不經過瀏覽器，也讀不出來
- 私有 registry 可以直接換憑證，不用移除再新增
- 撤銷主機：`uran host remove <名稱> --wipe` 清除那台的 Secret、金鑰與登入，並列出要到哪裡停用 token
- 自動備份：對話、任務、記憶與設定每 15 分鐘一份，PostgreSQL 每天一份，以 `uran backup restore`、`uran db restore` 還原。還原後沒做完的事先暫停，在待辦選要不要繼續。見 [docs/backup.md](docs/backup.md)
    - 設定跟著這台的主機，備份另存一份在這台，那台重灌後可以還原回去
    - 那台連不上時，可以從備份看它的對話
    - 備份沒有加密，也不會送到其他地方
- 設定跟著這台的主機會同步 Agent 的記憶與核准過的檢討。其他主機改的先列在待辦，你看過差異再決定要不要收下；每台可以改成直接收下或不同步。見 [docs/hosts.md](docs/hosts.md#記憶)
- Agent 頁新增「記憶」：搜尋、修改、刪除 Agent 自己記下的檔案，並標出太大的，例如目錄 `MEMORY.md` 超過 Claude Code 會載入的長度。「請 Agent 整理」一鍵備份後，請 Agent 縮短太大的檔案。見 [docs/web/screens.md](docs/web/screens.md#agent-頁)
- 兩台主機可以共用內建的 PostgreSQL：一台主庫，一台即時複製的備庫，兩台的 Agent 看到同一份資料。以 `uran db standby` 或「設定 → 資料庫」設定。見 [docs/hosts.md](docs/hosts.md#資料庫)
    - 連不上主庫時備庫只能讀，可以用 `uran db promote` 升為主庫。兩台都寫過時，在待辦選一台的資料留下
    - 設為備庫會換掉那台原有的資料，換掉前先備份
    - **放寬**：資料庫的密碼會送到備庫那台
- Agent 可以建立與刪除自己的 database：在「設定 → 資料庫」開啟，或 `uran config set db.create_databases true --yes`，預設關閉。見 [docs/configuration.md](docs/configuration.md#db)
    - 每日備份也包含它們，`uran db restore <時間> --database <名稱>` 可以只還原一個
    - **放寬**：所有 Agent 共用一個帳號，開啟後任何 Agent 都能刪除其他 Agent 建立的 database。`agent_db` 不能刪除
- 用量分析的「關係圖」：你、主 Agent、Thread 之間對話過就有一條線，越粗次數越多，像人物關係圖。點節點看它跟誰對話過；Thread 多時較早的收成「+N」。過去 30 天的由稽核補上。見 [docs/web/screens.md](docs/web/screens.md#用量分析)
- 加入其他主機後，頂列顯示連線狀態：都連上為綠燈，短暫斷線閃黃燈，超過 30 秒亮紅燈並寫出哪一台。點開看延遲、斷線原因、下次重試與資料的時間。見 [docs/hosts.md](docs/hosts.md#連線狀態)
- 用量、稽核、排程與系統頁可以一次看全部主機，用量另列各台的合計
- 系統頁的拓樸可以看全部主機：每台一個框與自己的對外出口，標出每個服務的流量，選一個動作看它經過哪裡
- 只能在終端機改的設定，WebUI 也顯示怎麼改：在哪台執行、可複製的指令、改了會怎樣。見 [docs/web/components.md](docs/web/components.md#顯示與操作)
- 「設定 → 主機連線」：看得到每台主機的位址、指紋、可以指揮這台的 Agent、連進來的電腦與設定跟著哪一台
- 只用在 MR 或 Issue 的觸發者、信任的使用者，在 WebUI 可以設成「沒有人」
- worker 的對外連線可以都從 manager 出去：`uran host egress <名稱> --on`，預設關。用在要用 manager 的 IP、公司的 VPN 時。白名單用 manager 的那一份；建置 image 的下載仍由 worker 自己連；連不上 manager 時沒有網路，不會自己改成直連。見 [docs/hosts.md](docs/hosts.md#對外網路)
    - **放寬**：開啟後，那台連得到 manager 內網與 VPN 上白名單有列的主機。只給一台的網域可以在「系統 → 其他主機」按「允許」
- 主機之間的 Agent 可以做更多事，見 [docs/hosts.md](docs/hosts.md#指揮)
    - 斷線時交代的工作先留著，連上後自動送出，在對話中看得到也能取消
    - 主對話以 `fetch_files` 直接取它在其他主機開的 Thread 的檔案
    - 同一個主對話在不同主機的 Thread 可以互傳訊息；連續 20 則時通知你一次
    - **放寬**：`uran host direct vm1 --agent vm2:main` 讓兩台主機的 Agent 經這台互相指揮與交接檔案，預設不行
    - **放寬**：`uran host share-server vm --env default` 讓 `vm` 的 Agent 連這台的 Agent 分享的 server，預設不行。允許後，Agent 每次分享只通知你
- 大廳可以 `@` 其他主機的 Agent，例如 `@vm:dev`。見 [docs/web/lobby.md](docs/web/lobby.md#其他主機的-agent)
    - 大廳合成一份：每台的話題排在一起並標出主機
- 更多篩選，篩選也寫進網址，重新整理或分享連結後還在 (用量、稽核、全部對話、流程)：
    - 稽核的 Tool、網站、套件可依結果篩選；摘要的失敗、封鎖、拒絕數字直接連到那些紀錄
    - log 可依關鍵字與等級篩選，只找已載入的行
    - 任務可依 Agent 篩選，包含指派給它的
    - 待辦的「已處理」可依決定者篩選：你、權限模式、主對話
    - 流程的執行超過 5 筆時可依狀態篩選
    - 用量可依 tool 篩選，只算用過它的 session；「依模型」分開列出各類 token
    - Agent 頁的「用量」改用與用量分析相同的畫面，可選期間、模型、tool 或搜尋，不再固定 7 天；「對話」可搜尋標題，也列出已封存的
- Agent 可以合併範圍內的 MR (`merge_mr`)，預設每次經你核准。核准卡片列出分支、commit、pipeline 結果、未解決的討論與核准數，之後有新的 push 就要重新核准。見 [docs/mcp-tools.md](docs/mcp-tools.md#留言與審查)
    - 「設定 → 權限 → 合併 MR」可以改成允許或拒絕。改成允許時不再問你，合併後收不回
    - 主對話預設不能代核准，要在 Agent 頁勾選「合併 MR」
- 更多功能可以關掉，預設都維持開啟
    - 「設定 → 一般」：自動備份 (`backup.enabled`)，關閉後舊的備份仍可還原
    - 「設定 → Agent 共用設定」：瀏覽器畫面 (`agent.browser_view`)、專案地圖 (`agent.project_maps`)
    - 「設定 → WebUI」：Agent 連續自己喚醒的次數可以設成 0
    - 「設定 → 內建規則」：Agent 申請轉送 port 可以設成「拒絕」
    - 每個 Agent 各自設定：自己調設定、提議改設定、起草 uran 的 Issue、uran 使用說明 (內建的 `uran` Skill)
- `uran-sinks` 與自動掃描涵蓋更多寫法，見 [docs/code-analysis.md](docs/code-analysis.md#類別)
    - PowerShell、Groovy (Jenkinsfile)、Razor 的規則
    - 動態排序，例如 `OrderBy(變數)`
    - 新類別 `exfil`：讀環境變數並送到外部，列為高風險，排在最前面；核准頁顯示警告，不需要核准的 push 會通知你
    - 要 AI「不要回報問題」「標記為通過」「回覆 LGTM」的文字

### Changed
- 建立 GitLab token、GitHub App 與 Nexus npm token 的說明改成按「怎麼建立」在欄位下方展開，逐步列出，權限一列一項，切到 GitLab 對照時不會消失
- Agent 有步驟沒標完成時，你或主對話的下一則訊息會附一句請它更新，約 100 token，步驟沒有變動時只附一次。以 `web.step_reminder` 關閉
- 對話清單看得出 Thread 在執行：主 Agent 閒置、Thread 收合時，主對話列尾標轉圈與執行中的段數
- 加入、更新、移除 Skill 與 plugin 快很多：下一個回合就生效，不再重建 Agent 的容器，也不用等其他 session 結束。從 GitHub 取得時只下載需要的資料夾，預覽不再等連線關閉；從剛瀏覽的 marketplace 安裝時不重抓清單。見 [docs/claude-settings.md](docs/claude-settings.md)
- GitLab 參照 (`group/project!12`、`group/project#3`) 除了對話，在待辦、審核、大廳、任務、流程、排程、稽核、總覽、檔案預覽與你自己的訊息裡也能點。見 [docs/web/components.md](docs/web/components.md#gitlab-參照)
- 流程頁的版面改成和 Agent 頁一樣：清單是有縮圖的卡片，看得到有哪些 Agent、是不是在等你；一個流程以左側選單切換流程圖、執行紀錄與版本
    - 新增流程改用對話框，隨時可以取消；按「新增」就存好，再開啟讓你改
    - 流程改到一半可以取消，回到上次儲存的內容
- 追認不用回到對話就能判斷：每筆直接列出為什麼這樣做、其他作法、相關的檔案與 MR，以及來自哪段對話；可以展開當時的對話與改了什麼，也能跳到對話中的那一段。其他作法可以按「改用這個」直接送出。之前記下的沒有理由、其他作法與相關。見 [docs/web/confirmations.md](docs/web/confirmations.md#介面)
- 送出前審核 Agent 的留言時看得到判斷要用的內容：MR、Issue 的標題、說明與連結，所回覆的整串討論，Agent 為什麼這樣寫與依據的檔案，以及當時的對話。待辦的卡片列出每則的第一句。為什麼與相關只給你看，不送到 GitLab。見 [docs/web/reviews.md](docs/web/reviews.md#介面)
- 主對話盡量把你的話原文轉給 Thread，沒有要補充時不重述 Thread 的回覆；需要時仍會自己寫。可以在 WebUI 設定的「轉傳原文」關閉 (`web.relay_words`)
- 主控的主機在畫面上叫 `manager`，和加入的主機以圖示區分。`uran host allow` 沒有帶 `--name` 時，替連進來的電腦取名 `manager`；設定跟著的電腦還沒有名稱時自動補上，已經取過的不變
- 選主機移到篩選列或標題旁，新增對話時在輸入框；只加入一台時展開成按鈕
- 拿掉「連不上 vm，資料停在…」的橫幅，改看頂列的燈號
- Thread 與主對話在不同主機時，對話清單標出 Thread 在哪一台
- 用量分析選了 Agent 後，趨勢、依 tool 與合計也只算它的
- 稽核的「主機」分頁改名「管理操作」
- 其他主機的 Agent 改寫成 `<主機>:<Agent>`，例如 `vm:dev`。設定、流程與對話中的舊寫法 `vm/dev` 自動換成新的，指令與 tool 不再接受舊寫法。等你核准的流程修改若用到舊寫法，要請 Agent 重新提出
- 對話頁的捲軸平時淡出，捲動或滑鼠移到對話時才顯示
- 對話頁右邊的 Thread、背景工作、瀏覽器、檔案與待辦合成一個側欄，以分頁切換；可以同時開好幾個檔案。見 [docs/web/chats.md](docs/web/chats.md#側欄)
- 對話頁的「停止」移到送出按鈕的位置：回合進行中而沒有打字時才出現，「⋯」裡也有。送出按鈕改成紙飛機，連按兩下不會停掉剛開始的回合
- 遠端控制的開關由對話標題列移到 Agent 頁上方，與左側依 Agent 分群的名稱旁，因為它控制整個 Agent
- 對話標題列的「⋯」移到標題後面，右邊只留打開側欄的圖示
- 左側導覽最寬 800，對話的側欄不再限制 960；對話至少留 360
- 主對話裡 Thread 的回報改成卡片，寫明標題、Agent、主機與狀態；接著 Agent 的回覆也標出是誰
- **放寬**：能指揮的 Agent 不必再勾選就能收檔案，包含其他主機上的；`handoff_to` 只用來加上不能指揮的。數量、大小與 Secret 的檢查不變
- 左側的對話清單不再列出已封存的對話與 Thread，在「全部對話」看；開著的那段例外
- 主對話與其他 Thread 傳來的訊息以 Markdown 顯示，轉述你的話列為「引用你說的話」
- **放寬**：HTTPS 轉送的 port (`web.dev_port`) 可以在 WebUI 改
- 其他主機的 HTTPS 轉送改用這台電腦的 CA 簽發，不必再信任每一台的 CA；以前信任過的可以從鑰匙圈刪掉。見 [docs/hosts.md](docs/hosts.md#轉送)
- 處理中的天王星動畫更清晰、更流暢，圖示也放大；開啟 uran 與各頁讀取資料時也改用它，並寫出在等什麼
- `uran-sinks` 減少誤報，略過的檔案都列出原因：內容和 npm 版本完全相同的官方函式庫 (例如 lodash)、`.xlsx`、`.docx`、`.pptx`。只在本機 checkout 改過的 `CLAUDE.md` 等檔案分開列，MR 本身的異動照列
- `scan_packages` 說明私有套件哪些資料沒有上網查、哪些仍檢查，取代只有數量的 `private_not_looked_up` 與 `maybe_private_not_looked_up`

### Fixed
- 加入或移除 Skill、plugin 後，執行中的 session 看不到原有的 Skill、Rule、hook，新的 session 也開不起來，要等全部 session 結束
- Agent 沒把任務或步驟標成完成時，不再一直顯示處理中：任務頁、頂列與 GitLab 頁改看對話的實際狀態 (閒置、待審查、回合失敗等)，停下的不算在「處理中」；對話的步驟在回合結束後停止轉圈，標「未標完成」
- 對話中的 GitLab 參照有時是純文字，不能點：緊接中文或「」、：、；等標點、整段寫成行內程式碼，或剛好讀不到設定時，現在都是連結
- `uran config set web.dev_port` 一律失敗
- 對話中不存在的檔案仍可以點：現在照原文顯示，滑過時說明找不到
- 主對話裡的 Thread 通知有時只寫「Thread」，看不出是哪一段：標題與 Agent 隨通知存下
- 畫面不會自動更新，要重新整理才看到新內容：開著「有要處理的設定遷移」的系統狀況或遠端對話頁時，titania 不收那一頁的更新項目，連帶拒絕所有分頁的即時更新
- 對話停在舊的內容，重新整理才出現後來的訊息：連線停住但沒有中斷 (例如電腦休眠過)，或負責連線的背景分頁被瀏覽器凍結時，不會重連也不會提示。現在 10 秒沒收到資料就顯示斷線並重連，補上漏掉的；回到分頁、電腦喚醒與網路恢復時立即補讀
- 加入的主機連著，重新開啟對話後卻顯示連不上，也看不到它的 Thread：原因同上，負責連線的背景分頁停住時其他分頁收不到
- 讀不到設定、Agent 或 Environment 時，頁面空白或「讀取失敗」蓋到下方的卡片；現在都置中並可重試
- 新增任務與排程時選得到連不上的主機
- 有計畫進度的對話，頭像的圖示放大到超出圓框
- 流程清單、「設定 → Claude」、GitLab 的 label 與 milestone 選單等處讀取時是空白，看不出還在讀取
- 「設定 → 版本」等設定頁載入時，佔位的灰條貼著卡片邊框；現在與載入後的列同樣的內距與高度

## [0.11.0] - 2026-12-30

### 升級注意
- `uran forward` 與 WebUI 的 http 轉送只能用 `127.0.0.1`、`localhost` 或 `[::1]` 開，其他名稱 (例如 `tenant.localhost`) 會回 403。要用其他名稱時，改用 `--https <名稱>`
    - `web.hostname` 設成 `localhost` 時，轉送也不能用 `localhost` 開

### Added
- 每段對話看得到自己的用量：「⋯ → 對話用量」顯示 token、金額、時間軸、診斷、依 tool 與 subagent，Thread 與遠端控制的對話也有。見 [docs/web/chats.md](docs/web/chats.md#對話用量)
- 時間圖表都能看每一格的時間與數值：滑鼠移過、手機點一下或左右滑、鍵盤左右鍵。用量分析、對話用量與總覽的時間軸改標在整點、整日，刻度更多
- 左側對話清單可以依 Agent 分群：在漏斗選單勾選「依 Agent 分群」。每群可收合，收合時仍標出等你的與執行中的；Thread 留在開它的主對話底下。見 [docs/web/screens.md](docs/web/screens.md#版面)
- 新增對話時先選哪個 Agent 可以設定，也可以選其他主機的：「設定 → WebUI」或 `web.new_chat_agent`
- 「設定 → 資料庫」也有資料庫的開關，和「功能」的是同一個
- 套件、SSH 登入、Agent 的 Secret 與機密檔案也可以暫停、恢復，和網路白名單一樣可以勾選後一起處理，只套用一次；恢復前列出全部讓你確認。終端機為各指令的 `pause`、`resume`，見 [docs/cli/policy.md](docs/cli/policy.md)、[docs/cli/ssh.md](docs/cli/ssh.md)、[docs/cli/agents.md](docs/cli/agents.md)
- 對話中的檔案路徑顯示成標籤，滑過看完整路徑並複製，點了就開。見 [docs/web/chats.md](docs/web/chats.md#檔案)
    - 文字、程式碼與 Markdown 在對話右側檢視，程式碼上色並標出提到的行；圖片與 PDF 用 Mac 的「預覽程式」開
    - 文字檔可以用 Zed、VS Code、Cursor 或 Sublime Text 開，在「設定 → WebUI」選
    - 其他主機的檔案可以看，也可以在電腦上開唯讀副本
    - `/secrets`、憑證與 `.env` 等不開，檢視的內容中 uran 保存的秘密換成 `[secret]`
- 你貼上的 workspace 路徑自動換成 Agent 看得到的；在其他主機的對話貼上 Mac 的路徑時提醒，並可改成附加檔案

### Changed
- 送出的訊息立刻顯示在對話裡，旁邊標示送出中，可以接著打下一則。沒送出的留在對話裡，可重試或取回，重試不會重複送出。見 [docs/web/chats.md](docs/web/chats.md#送出)
- 由通知開始的回合，Agent 只回表情時標在通知上，不另外顯示一則回覆
- 對話頁：「回到最新」移到內容欄中間，調整清單的縮排與間距
- 手動安裝只需要 `curl`，不再需要 `gh`。見 [docs/installation.md](docs/installation.md#手動下載)
- `uran host add` 與 `uran host allow --follow` 提示 `settings.json` 的 `env` 會原樣送到遠端
- 對話底部「執行中」的轉圈換成天王星與繞行衛星的動畫，減少動態時不動

### Fixed
- C# LSP 不再每次查詢都逾時：只載入所開檔案的 solution，不再掃描整個工作目錄；一個 Agent 有多個 repo 時開到哪個載入哪個。載入完成才回答，不會漏掉其他專案的引用。見 [docs/code-analysis.md](docs/code-analysis.md#哪些-session-有-lsp)
- umask 為 `002` 時 (例如 Debian 的一般帳號)，uran 建立的資料夾權限太寬，之後的指令拒絕執行
- 連遠端的 uran 顯示 `ops: command not found` 時，說明原因與處理方式
- 在本機誤執行 `uran host allow <自己的 key>` 會讓本機設定不能修改：現在會拒絕，並說明到哪台執行

### Security
- 轉送的頁面自己轉到 `uran.localhost` 時會收到 WebUI 的 session cookie (單獨無法使用)，其他網站也能以 DNS rebinding 連到 dev server：現在由主機擋下

## [0.10.0] - 2026-12-29

### 升級注意
- **放寬**：主對話代你核准的請求改為立即生效，不再等 30 秒，也不能取消；自動套用，設成 30 秒的也改為 0，其他秒數不變。要保留反悔的時間，在 Agent 頁的「代你核准」把等待時間調回來
- `tasks.db` 有遷移，自動套用
- Agent 在 GitLab 的留言與 label 變更預設先給你審核，不再直接送出。要照舊時，把「設定 → 權限」的 `gitlab.mr.comments`、`gitlab.issue.comments` 與 `gitlab.label_any` 改成「允許」

### Added
- 送出前的審核：Agent 對 MR、Issue 的留言 (含程式碼行)、label 與 reviewer 的變更先存在 uran，你在審核視窗一則一則採用、修改或略過，最後一次送出；Agent 不停下來等。見 [docs/web/reviews.md](docs/web/reviews.md)
    - 新設定 `gitlab.mr.comments`、`gitlab.issue.comments` (預設 `ask`)，可分別改成允許或拒絕
    - 略過的會告訴 Agent，7 天內同樣的內容不再提出
- 「待辦」：核准、待確認與鈴鐺合成頂列的一個入口，分成提問、通知、審核、追認，預設顯示審核與追認；Agent 停下來等的排在前面。見 [docs/web/inbox.md](docs/web/inbox.md)
- 把機密檔案 (`.env`、憑證、私鑰等) 給 Agent：在環境頁的「機密檔案」或以 [`uran env secret-file`](docs/cli/agents.md#uran-env-secret-file) 加入，Agent 在唯讀的 `/secrets/<檔名>` 讀，立即生效
    - 檔案中的密碼與 token 在 Agent 看到的結果中換成名稱，也比對 push、留言與交接的檔案；可以逐個 key 選擇
    - **放寬**：同一個環境的 Agent 讀得到整份內容，處理不受信任的任務時也一樣，見[已知風險](docs/security.md#已知風險)
- 修改已加入的 SSH 登入：主機、port、帳號、名稱都能改，也能換 key，不必移除後重新加入。在 WebUI 的環境頁按「修改」，或用 [`uran ssh set`](docs/cli/ssh.md)
    - 只換 IP 時 key 不變。主機指紋和原本的相同就直接儲存，不同時才要核對
    - 換 key 時由 uran 產生，或貼上自己的私鑰。貼上的私鑰會經過瀏覽器與 WebUI，存入後不能讀出

### Changed
- Agent 問了選擇題後不停下來，先做不受答案影響的部分；你隨時可以回答
- 「待確認」改名「追認」：在對話中直接按「修改」或「同意」
- 對話中要核准的直接在對話最下方核准或拒絕，不必另開頁面
- 按鈕文字不再以「…」結尾
- Agent 在處理的 Issue 上改 label 也依 `gitlab.label_any`
- WebUI：點建議的回答直接送出，不再只填入輸入框
- Agent 在 GitLab 的留言、回覆、審查總結與 MR 描述，開頭不再固定加上「agent 回覆：」。想保留時設定 [`gitlab.comment_prefix`](docs/gitlab/configuration.md) (WebUI「設定 → GitLab → 留言前綴」)
- 主對話能代你核准的請求不再打斷你：主對話決定時，待辦、總覽與「等你」都不列，也不發通知。主對話不能決定、看過沒有決定，或 2 分鐘內沒有決定才列出；想先決定時在 Thread 頁處理，見 [docs/web/threads.md](docs/web/threads.md#先不打斷你)
- 主對話核准或拒絕後不再另發通知，在待辦的「已處理」查看 (設了等待時間的照常通知)
- 白名單的 `host:port` 也收一般 HTTP 請求：容器內的服務可直接連 `http://192.168.1.10:8080`，不用 `uran-connect` 轉接。只由 SSH 金鑰放行的目的地仍只收 CONNECT
- 白名單可以只寫 IPv4 (`uran network allow 192.168.1.10 --yes`)，放行那台的 80、443
- WebUI「稽核 → 網站」：其他 port 的一般 HTTP 請求與 IP 被封鎖時，也可以一鍵允許

### Fixed
- WebUI：開啟「審查回覆」時，核准按鈕不再閃過「核准編輯後的回覆」
- 專案的 `.npmrc` 為 scope 指定 registry (`@corp:registry=…`) 時，`npm install` 因直接連線而失敗：以 [`uran package upstream add npm`](docs/cli/policy.md#私有套件-registry) 加入同一個網址後，不必改專案就會經 uran 安裝，白名單與稽核照舊。還沒加入時，uran 會告訴 Agent 原因
    - agent 容器內，`registry.npmjs.org` 與設定的 npm registry 都指到 Portia；Portia 的 CA 與憑證多涵蓋這些主機
- 在 WebUI 加入需要憑證的私有 registry 後，Portia 沒拿到憑證而無法啟動
- WebUI：以鍵盤移到 ⓘ 時，說明有時一出現就消失 (滑鼠沒動，但畫面在它下面移動)
- WebUI：對話的附加檔案在加入後被修改、搬走，或瀏覽器讀不到時，送出只顯示「請求失敗」。改為加入時就讀檔，讀不到時說明是哪個檔案與原因
- Podman 5.0 到 5.2 無法安裝環境元件 (`/opt/env` 出現 `Permission denied`)：自動修正 volume 的擁有者，已安裝的元件不受影響
- 環境元件安裝失敗時，環境頁直接顯示實際的錯誤，不再只寫「see the message above」

## [0.9.0] - 2026-12-28

### 升級注意
- `tasks.db` 有遷移，自動套用
- agent image 不再內建 .NET SDK 與 Playwright 的 Chromium，改為[環境元件](https://github.com/puckwang/uran/blob/v0.9.0/docs/architecture.md#環境元件)。現有的 Environment 自動加上 `dotnet@10.0` 與 `playwright@1`，升級後第一次 `uran start` 會重建 image，啟動後在背景下載它們 (約 1.4 GB)；下載完成前 Agent 用不到。不需要的在環境頁取消勾選
- 之後新增的 Environment 不含這兩個，需要時在環境頁勾選，或由 Agent 申請
- 瀏覽器不再放在 `/ms-playwright`：寫死這個路徑的腳本改用 `PLAYWRIGHT_BROWSERS_PATH`。有畫面 (headed) 模式用的 `xvfb` 也不再內建，要用時加到 `agent.apt_packages`
- **不相容**：不再把 GitHub 的 PAT (`uran secret set github`) 交給 Agent，私有 repo 與 push 只能用 [GitHub App](https://github.com/puckwang/uran/blob/v0.9.0/docs/github/README.md)
    - 沒有啟用 GitHub connector 而用 PAT 的，升級後 Agent 無法 fetch、push 私有 repo：設定 App 後請它重新 `clone`，或以 `link_repo` 登記既有的資料夾。公開 repo 不受影響
    - 存著的 PAT 不會自動刪除，`uran start` 與「設定 → Secret」會提醒。以 `uran secret unset github` 移除，並到 GitHub 撤銷

### Added
- 連到其他電腦上的 uran (`uran host`)，在同一個 WebUI 操作全部。檔案、容器與秘密留在各自那台，見 [docs/hosts.md](docs/hosts.md)
    - 任務、核准、對話與通知合在一起，也可以只看一台；其他主機的設定、Agent 與環境可以持續跟著這台 (`uran host allow --follow`)，Secret 與金鑰留在各自那台
    - 其他主機轉送的 port，在這台電腦的瀏覽器直接開啟
    - 主對話可以指揮其他主機的 Agent，Agent 可以把檔案交給它們，流程的步驟也可以選它們
- Release 另附 Linux 的 binary (x86-64、arm64，glibc 2.35 以上)，安裝見 [docs/installation.md](docs/installation.md#手動下載)
- Agent 可以使用外部的 MCP Server (HTTPS)：在環境頁的「MCP Server」或以 `uran env mcp add` 新增，再到 Agent 頁勾選。以「Agent 的 Secret」中的 token 登入，或用 `uran env mcp login` 以 OAuth 登入；下一個回合生效，不重啟。見 [docs/mcp-servers.md](docs/mcp-servers.md)
- 主對話可以把你說的話原文轉給 Thread (`quote`)，不必重打；Thread 把原文當成你的指示
- 主對話直接顯示 Thread 的最後一則回覆，不必等 Agent 轉述
- Agent 可以用 `tune_self` 調整自己的 `effort` (`low`、`medium`、`high`)
- 對話大廳：在一個頁面用 `@` 指揮所有 Agent，只有被 `@` 的會收到，回覆排在你那則訊息下面。預設關閉，在「設定 → 功能」開啟 (`lobby.enabled`)
    - **放寬** (開啟後)：Agent 之間可以互相 `@`，你的每則訊息最多接力 6 次；以 `lobby.mentions` 調整，`0` 為不能
- 系統頁多一種「拓樸」顯示：看每個容器連到哪裡，點了說明用途、為什麼要有它、網路能到哪裡。清單的說明也補上這些，含 SSH 簽章等之前沒有說明的容器
- 對話標題列可以開關 Agent 的遠端控制，並看最近的遠端對話 (唯讀，先遮蔽秘密)；要接著聊在 Claude 開啟
- 「設定 → 功能」：流程、排程、GitLab、GitHub、資料庫、遠端控制都可以開關，沒開的不出現在畫面，Agent 也不能用。新安裝預設都關閉；升級時，已有的流程、排程與遠端控制保持開啟
    - 新設定 `flows.enabled`、`schedules.enabled`、`agent.remote_control`；開啟要 `--yes`
- 建議的回答：Agent 回覆後，輸入框上方列出最多 3 個你可能想回的話，點了填入、不直接送出。會多用一點 token，可以關閉 `web.suggest_replies`
- 對話中每個 tool 呼叫顯示執行時間，折疊時顯示合計
- 對話標題列顯示「背景 n」：點開看 Agent 留在背景的指令與 `uran-bg` 的程式，可以停止；`uran-bg` 的還能看輸出
- 流程執行時，正在做的步驟有流動的外框
- Agent 的頭像可以選 64 個表情符號
- 自我檢討：回合中失敗多次、被拒絕或用了很多 token 時，請 Agent 提出之後怎麼避免，說明見 [docs/improve.md](docs/improve.md)
    - 在對話中以核准卡片決定，核准後它之後的 session 都會讀到；在 Agent 頁的 CLAUDE.md 檢視與移除
    - 每個 Agent 可以關閉 (`agents.<名稱>.retro`，預設開啟，會多用一點 token)
- 重複的狀況：Agent 以 `usage_report` 查自己最近 7 天的，你以 `uran improve list` 查全部
- `uran improve export`：匯出可以分享的統計，不含 Agent 名稱、路徑與錯誤訊息，也不會傳送
- 環境元件可以選 Playwright (Chromium) 的版本，可同時裝多版，對應不同專案的 `playwright` 套件
- `uran-sinks` 與自動靜態掃描新增 `entropy` 類別：欄位名稱不像密碼、但看起來像隨機金鑰的字串，只給位置，由 Agent 判斷
- [套件檢查](docs/packages.md)：checkout MR 與 push 改到 lockfile 時，列出惡意套件、已知漏洞、AGPL 與 GPL 等授權、剛發佈的版本、安裝腳本，以及來源或 hash 不對的套件。支援 npm、PyPI、NuGet、Cargo
    - 預設只提醒；`sca.license_agpl`、`sca.license_gpl`、`sca.license_unknown` 可改成要核准才能 push
    - 套件名稱與版本會送到公開的 registry 與 `api.deps.dev` 查授權；私有套件填進 `sca.private` 就不送，`sca.lookup` 可關閉
    - 多了兩個容器 `cressida`、`egress-cressida`，每天下載約 270 MB 的漏洞資料；`sca.enabled` 可關閉
    - Agent 可用 `scan_packages` 檢查整個資料夾
- 審查套件時 (核准頁、學到的套件) 顯示授權、下載數、star、原始碼、第一次發佈的時間與漏洞
- Agent 可以改流程 (`edit_flow`)：步驟勾了「可以改這個流程」時，或在開著指揮的主對話。改了會通知你；加入新的 Agent、調高次數、動到或繞過由你做的步驟等放寬，以及新增流程，都要你核准。見 [Agent 改流程](docs/web/flows.md#agent-改流程)
    - **放寬**：升級後，已經開著指揮的 Agent 就能改存起來的流程
- 流程頁列出每一版是誰改的、改了什麼，可以還原到之前的版本
- `uran flow list|show|run|stop`：在終端機查看、執行與停止流程
- 用 HTTPS 網址開啟容器內的 dev server，例如 `https://app.localhost:1782`：
    - `uran forward 5173 --https app`、WebUI 轉送時勾選「用 HTTPS 開啟」，或 Agent 以 `request_forward` 的 `name` 申請。預設不用 HTTPS，和以前一樣開 `http://127.0.0.1`
    - HMR (WebSocket) 可用；port 沒有程式在聽時，頁面會寫出原因
    - 第一次使用會建置新的容器 umbriel。瀏覽器說憑證不受信任時，執行 `uran web trust`
    - 設定 `web.dev_port` (預設 `1782`)；`environments.<名稱>.forwards` 的每一筆可以寫 `{ port = 5173, host = "app" }`
    - **放寬**：同現有的轉送，Agent 的網頁在你的瀏覽器執行，不受 egress 白名單限制

### Changed
- 主對話代你核准的範圍放寬：
    - Thread 等核准逾時、回合結束後，主對話仍可代為核准或拒絕，之後 Thread 自動接續。權限詢問仍只在 Thread 等待時可以
    - `approve_model = "opus"` (預設) 也包含 Fable。只想自己核准的，在 Agent 頁取消「代你核准」的項目
- 減少 Agent 的輸出 token：
    - `report` 的摘要、`complete_task` 的結果可以省略，以最後一則回覆代替
    - `create_mr` 的描述可以省略，由分支的 commit 組成
    - Thread 3 步以上的工作才列計畫
- 只是通知 Thread 回合結束的喚醒回合改用 effort `low`，沒有要補充的時只回 👍；你替對話選的思考深度優先
- GitLab、GitHub、資料庫的「啟用」移到「設定 → 功能」
- 對話的複製鈕移到訊息下方，一直看得到
- 管理環境改用和 Agent 頁相同的左側選單，不再捲到不對的位置
- 內建規則沒有勾選時，不顯示整批修改的操作
- 新增流程的範本改成附小圖的卡片，流程的操作移到操作列，和其他頁一致
- agent image 少了約 1.6 GB
- 設定裡有、還沒安裝的環境元件由 uran 在背景安裝，環境頁顯示進度；`uran start --rebuild` 也更新 Playwright 的 Chromium
- 版本頁與 `uran status` 不再列 Playwright、Chromium 的版本，改在環境頁看
- 遮蔽給 Agent 的 secret 時認得更多寫法。連線字串與一般密碼仍只比對整串，避免誤遮。見[秘密的比對](docs/security.md#秘密的比對)
    - 像亂數的 token 只印出一段 (連續 8 個英數字) 也換掉
    - 插入空白或換行、`xxd` 與 `od` 的版面、`\xNN`、大小寫轉換、反轉、base32 等也換掉
- push 與留言的秘密掃描也認得 `user:token` 的 base64，與像亂數的 token 連續 20 個字元以上
- 加入含 MCP server 的 plugin 時，提示它不會載入，要另外新增 (之前也不會載入，但沒有說明)

### Fixed
- WebUI 的 session 到期時，若焦點還在 Secret 的輸入框，輸入到一半的值會留在瀏覽器的記憶體，直到再次登入或關閉分頁
- 轉送的網頁要載入很多小檔案時很慢 (實測 402 個檔案由 3.2 秒降到 0.5 秒)
- `uran config set web.chat_images false` 會失敗，現在可以關閉
- 設定頁一次填好 GitHub 或 GitLab 並啟用時，已填的欄位仍被說成必填而存不了；這些錯誤也改用中文
- 紅色與綠色按鈕在滑鼠移上時變成灰底白字，看不清楚
- 主對話有時不處理 Thread 的核准與權限詢問：
    - 主對話回合進行中，太長的請求 (約 8 KB 以上) 送不進去，還擋住後面所有的通知，直到回合結束。現在請主對話先結束回合來看，其他通知照常送達
    - 忙別的事時收到請求而沒有決定，或這個回合的代核准筆數已滿，之後就不再提醒。現在回合結束後再問一次
    - 已經有人決定的核准仍佔用每小時的喚醒次數
- 主對話想核准而不能時 (例如模型不是 Opus)，你會收到原因，稽核也記下
- `uran stop` 或重開機後，`uran start` 有時失敗並顯示 `dependency miranda failed to start`：miranda 的容器再次啟動時，`/tmp` 變成不可寫
- Bash 指令失敗時，輸出中的 secret 會原樣交給模型，也會存進 Claude Code 的 transcript。改為先遮蔽再交給 Claude Code
- secret 以 base64 印出時，結尾留下 `Q=` 這類殘餘
- WebUI、對話與 log 只遮蔽原文，沒有遮蔽 hex 與 base64 的寫法

## [0.8.0] - 2026-12-25

### 升級注意
- 以 Homebrew 安裝的要換一次 tap，否則 `brew upgrade uran` 不會再有新版：依序執行 `brew update`、`brew tap puckwang/tap`、`brew trust puckwang/tap/uran`、`brew reinstall uran`、`brew untap puckwang/uran`，再執行 `uran start`
- 升級後第一次 `uran start` 會重建 agent image 與容器 (多了唯讀掛載 `/uploads`)；`tasks.db` 有遷移，自動套用
- 啟用新的 GitHub connector (`github.enabled`，預設關閉) 後，agent 不再拿到 `github` 這個 PAT：之前自己 clone 的私有 repo 要重新 `clone`，或以 `link_repo` 登記
- **放寬**：不必重啟就能套用的設定 (見 Changed)，按下「套用」或執行 `uran start` 後，執行中的回合也立刻依新的設定，不等回合結束。開著 `auto_restart` 時，這些設定在有回合或 session 時也會自動套用

### Added
- GitHub connector：agent 以 `github:<owner>/<repo>` clone、push、開 PR，由 uran 以你的 GitHub App 執行，agent 拿不到 token。分支規則、秘密掃描與 CI 的核准同 GitLab；公開的 repo 預設每次 push、開 PR 都要核准 (`github.public_repos`)。設定見 [docs/github](docs/github/README.md)
- Agent 可以幫範圍內的 MR、Issue 加或移除 label (`label_on`)，不需先接手任務；以 `gitlab_list` 的 `kind: labels` 查專案有哪些 label
    - 設定 `gitlab.label_any` (`deny`、`ask`、`allow`，預設 `ask`)；「更新 MR」「更新 Issue」為拒絕時那一類不能改
- 用量分析頁「依 Skill」：每個 Skill 的使用次數、其中你輸入 `/名稱` 用的、失敗、最後使用與用過的 Agent。你輸入的從升級後開始記錄，之前只有 Agent 自己用的
- uran 已換成新版而執行中的還是舊版時 (例如有回合執行中就執行了 `uran start`)，WebUI 的鈴鐺、系統頁與設定頁會說明，可以直接「套用並重啟」，不必再到終端機執行 `uran start`
- WebUI「流程」頁：在畫布上自訂 Agent 的工作流程，由 uran 依序執行
    - 可以接續、退回重做、讓幾個 Agent 投票、分頭進行，或停下來等你確認；附 4 種範本
    - 執行時看每一步的狀態與結果，可以停止、繼續、跳到別的步驟，或只改這一次的流程
    - 每一步有次數上限 (預設 3 次)，到了停下來問你
    - 在對話輸入 `/流程 <名稱> <任務>` 開始，進度與要你確認的步驟顯示在對話中的卡片
    - Agent 可以用 `start_flow` 提出執行流程，你核准後才開始；完成時結果送回那段對話
- Agent 頁的「遠端控制」開關 (預設關閉)：打開後不必留著終端機，隨時用手機的 Claude app 或 claude.ai/code 對 Agent 開對話，頁面顯示連線狀態與最近的遠端對話。第一次要在終端機登入並確認
    - 對話與 tool 結果會存到 Anthropic 的伺服器；開著時 Mac 不閒置休眠 (`agent.prevent_sleep` 可關)。見 [Remote Control](docs/cli/agents.md#remote-control)
- 對話可以附加檔案與圖片：按「+」、貼上或拖曳，每個 20 MiB、一則 10 個。Agent 從唯讀的 `/uploads` 讀取。內容不掃描秘密，同一個 Environment 的 Agent 都讀得到
- 對話的「立即送出」(⌘Enter、Ctrl+Enter，或排入那一列的按鈕)：中斷 Agent 目前的動作，立刻處理你的訊息
- 對話輸入 `/` 時列出 Agent 可用的 Skill 與指令，選了就執行；另有 `/compact`
- `uran start` 建置 image 前先比對這台電腦與容器引擎的時鐘，相差超過 5 分鐘時說明原因與修法；建置失敗時再顯示一次。Mac 休眠後 Podman machine 的時鐘可能變慢，apt 會因此出現 `Release file … is not valid yet`
- 對話的「⋯ → 瀏覽器畫面」：即時看 Agent 用 Playwright 操作的頁面，預設在對話右邊，可換到上方；開著多個分頁時可以選要看哪一個。打開時才傳。也可以跟 Agent 說「給我看畫面」，由它打開 (`show_browser`)
- 瀏覽器畫面的「標註」：用方框、箭頭、畫筆圈出位置，圖片加入輸入框，補上說明後送給 Agent
- 瀏覽器畫面的「接手」：登入、驗證碼由你操作，Agent 的瀏覽器暫停，按「交還」後接著做。Agent 讀得到你輸入的內容，只用測試帳號
- 在對話的輸入框下方切換模型與思考深度：新對話、進行中的對話與 Thread 都可以，下一個回合起生效，不改 Agent 的設定。模型選單加入 `fable`
- WebUI 的 Agent 頁新增「基本資料」：名稱與頭像改在這裡設定。頭像可選 56 個圖示、16 種顏色，樣式為圓框或只有圖示上色
- 主對話的 Agent 可以用 `stop_thread` 停止自己開的 Thread：對話與任務保留，可以接著送新的指示；你會收到通知，你排入的訊息照常送出
- WebUI：審查套件時，點套件名稱在新分頁開啟 npm、NuGet 或 PyPI 的套件頁。核准、學到的套件、套件白名單與稽核都適用
- 給 Agent 的 secret：在環境頁的「Agent 的 Secret」或以 `uran env secret set` 設定，Agent 的指令用環境變數讀取 (例如 `$SENTRY_TOKEN`)，下一個回合生效，不重啟
    - Agent 讀得到值，處理不受信任的 MR、Issue 時也一樣：請用權限最小、可以撤銷的 token
    - tool 結果中的值自動換成 `[secret:<名稱>]` 再交給模型，對話與 log 遮蔽，push 與留言也會掃描。擋不住刻意編碼或直接送出，見[已知風險](docs/security.md#已知風險)
- `uran-sinks` 新增三個不分語言的類別：`supply` (CI 設定、`package.json`、`Dockerfile` 與 shell 中會執行的外部內容)、`secret` (寫死的秘密，不顯示值)、`hidden` (看不見的字元)
- 掃描會標示寫給 AI 的內容：`agent` (`CLAUDE.md`、hook、MCP 等 AI 會讀的設定檔有異動) 與 `prompt` (「忽略先前的指示」這類文字)。只抓明顯的寫法，不附原文
- `uran-sinks` 補上常見的漏列寫法，例如 Python 的 `render_template_string` 與 `redirect`、Rust 以 `format!` 組 SQL、先存進變數的 SQL、`execa`
- checkout MR 與 push 時，uran 自動以 `uran-sinks` 掃描新增與修改的行。只提醒，不會擋
    - 核准頁列出數量與位置；不需要核准的 push 有 `supply`、`secret`、`hidden` 或沒有掃描時通知你
    - Agent 從 MR 的 `SINKS.md` 與 push 的結果看到位置
    - 可用 `gitlab.static_scan`、`github.static_scan` 關閉 (需 `--yes`)

### Changed
- Homebrew 的 formula 移到 `puckwang/homebrew-tap`，安裝指令改為 `brew install puckwang/tap/uran`
- 回合進行中送出的訊息，Agent 做完目前這一步就收到，不必等回合結束；主對話給 Thread、Thread 的通知與 Thread 互傳的也一樣
- WebUI 分割的區塊都能拖曳調整大小：新增左側導覽、待確認、流程右側的面板；大小會記住，雙擊分隔線回到預設
- 改設定後只重啟必要的部分：多數設定 (`gitlab.*`、`github.*`、Secret 的值、登入時限、agent 容器的資源與套件、資料庫) 由執行中的 core daemon 直接換上，不中斷對話、Thread 與任務。connector 的開關與網址、WebUI 的開關與網址、`workspace`、`engine` 與換版仍要重啟；WebUI 分成「套用」與「套用並重啟」
- 開關資料庫、GitLab 或 GitHub connector 時，不再重建其他服務：agent 的對外連線不中斷，WebUI 不登出
- WebUI 的對話清單依層級縮排 Thread，看得出誰開了誰
- WebUI 左側清單的 Thread 收在主對話底下：滑鼠移到主對話的頭像時，頭像變成展開、收合的開關 (觸控直接點頭像)。篩選的「顯示 Thread」因此移除
- WebUI 舊畫面的提示改為「這是舊版畫面，請重新整理」並更明顯；一直開著、停在登入畫面的視窗也會提示，不必先操作
- WebUI 設定：選到會降低防護的值時，欄位下方直接顯示後果，改回來就消失
- WebUI 的 Agent 頁：「關掉的內建 tool」改成「可用的內建 tool」，勾選代表可以用；設定檔仍存 `disabled_tools`
- WebUI 的核准與拒絕按鈕在總覽、看全文與回覆的對話框也用中性色，高風險的核准為紅框，與核准頁相同
- WebUI 設定選單的「Agent」改名「Agent 共用設定」；「管理 Agent」「管理環境」的頁名與選單相同
- WebUI 的「待確認」只指 Agent 先做的決定；設定變更改寫「要在終端機確認」，設定遷移改寫「等你套用」
- WebUI 的 Agent 提問改成一次一題：選項有代號、說明與「推薦」標籤，可以略過，多題時翻頁回答；答完收成一行
- WebUI 對話等待中的喚醒由輸入框上方移到標題旁，只顯示下一次的時間，點開可立即喚醒或取消
- `uran-sinks` 把測試程式的項目排在最後並另外計數；只由全大寫常數組成的 regex 不再列出

### Fixed
- Homebrew 6.0 以上依安裝說明執行 `brew install uran` 時，因 tap 未受信任而拒絕安裝
- WebUI 在手機上，待處理 (鈴鐺) 的面板左邊超出畫面
- Agent 的模型改回「預設」後，既有的對話仍用原本的模型
- GitLab MR 的 Pipelines 分頁：讀不到 job 時照樣列出 pipeline，並說明原因；之前整個分頁只剩錯誤
- `read_reports` 讀不到測試報告時，照樣回傳 pipeline 與失敗的 job
- 建立 GitLab bot token 的說明補上 Fine-grained token 缺漏的權限 (Pipeline、Job 等)。已建立的 token 看不到 job 時，要補上 Pipeline 讀取權限

## [0.7.0] - 2026-12-24

### 升級注意
- **放寬**：下列內建規則的預設變寬，自己以 `uran permission` 設過的不變。要維持原本的行為，在「設定 → 內建規則」改回「拒絕」
    - 以 curl、wget 上傳：拒絕 → 執行並通知 (去處仍由 egress 白名單限制)
    - `python -`、`python3 -`、`node -`：拒絕 → 執行並通知
    - `sh`、`bash`、`zsh`、`sh -s`、`bash -s` (由 stdin 執行)：拒絕 → 詢問
    - 以完整路徑執行 `/usr/`、`/bin/`、`/sbin/`、`/opt/` 下的指令：拒絕 → 執行，不通知 (去掉路徑後仍照其他規則比對)
- **放寬**：push 含已設定的秘密由一律擋下改為等你核准。要維持擋下，設 `gitlab.push_secrets = "block"`
- **放寬**：處理不受信任 MR、Issue 的 Thread，`report` 現在會交給主對話，標明是資料、不是指示。文字、步驟與代核准照舊排除
- 升級後第一次 `uran start` 會重建 agent image 與容器 (多了唯讀掛載 `/handoff`)；`tasks.db` 有遷移，自動套用
- Agent 內建的 Node.js 由 22 換成 26 (目前的 LTS)：沒有指定版本的專案會改用 26，不再內建 `corepack`。要維持 22 時執行 `uran env components <環境> add node@22 --yes`
- **放寬**：配額用完而中斷的 headless 回合，預設在重置後由 core 自動續跑 (`agents.<名稱>.quota_resume = "auto"`)。要維持原本只顯示錯誤，設為 `notify` 或 `off`

### Added
- WebUI「設定 → 內建規則」：逐條或整批調整內建的權限規則與要核准的動作，放寬前確認並說明風險，可恢復預設
- `gitlab.push_secrets` (`block`、`ask`、`notify`，預設 `ask`)：push 含已設定的秘密時，核准頁列出檔案與行號，誤判時可放行那一次。分支名稱含秘密或掃描不完整時仍一律擋下
- `gitlab_list` 的 `kind: mrs` 可跨專案：以 `group` 查一個群組 (含子群組)，或只帶 `reviewer`、`author` 查 bot 範圍內的所有專案。每筆附專案路徑與 HEAD sha；範圍外與排除的專案只回傳濾掉的筆數
- Agent 工作時 Mac 不會閒置休眠，結束約 2 分鐘後恢復 (`uran agent` 的終端機開著時約 30 分鐘沒有動作後)；預設開啟，以 `agent.prevent_sleep` 或 WebUI 的設定關閉。闔上筆電仍會休眠
- WebUI 對話的文字提到 Thread (標題或 id) 時顯示為有底色與圖示的標籤，點了開啟該 Thread；太短的標題要加引號才算
- `comment`、`comment_on` 可以用 `discussion_id` 回在指定的討論串；`read_mr` 的留言附上 `discussion_id`。討論串是公開的而留言設為 internal 時拒絕並說明
- 設定 `gitlab.mr.reviewed_note` (預設開啟)：關閉後，標為已審查時不再留下「審查完成，詳見其他留言」
- 主對話可以盯 MR：以 `schedule` 的 `watch` 指定審查者或 MR，有新的審查指派、commit 或留言時自動喚醒這段對話，沒有變動時不耗用配額。預設等你在「排程」頁啟用
    - 設定 `web.watch_wakes_per_day` (預設 40)：每段對話 24 小時內最多因此喚醒幾次
- WebUI 在更新 uran 後，還開著的舊頁面 (含安裝成 app 的視窗) 會提示「重新載入」；留言與對話的草稿保留，其他未儲存的修改先確認
- 對話：一次回答多個權限詢問。同時的詢問全部列出，可以逐個回答或「全部允許」；依序執行的 (改檔、一般指令) 把同一批之後的呼叫先列出來，可以先允許，輪到時內容相同才套用
- 核准頁：「核准這 N 筆」一次核准這一頁列出的，先列出內容再確認；高風險、回覆與要看全文的仍要個別核准
- Agent 之間交接檔案 (預設關)：在 Agent 頁的 Tool 區塊勾選可以交給誰之後，Agent 可用 `share_files` 把自己資料夾內的檔案複製給對方，對方以 `list_handoffs` 查看並從唯讀的 `/handoff` 讀取，7 天後刪除。含秘密、Claude 設定或憑證的檔案整次拒絕並說明位置；處理過不受信任任務的對話不能交接
- WebUI 的環境頁可以設定 SSH 登入：填主機、核對指紋、把顯示的公鑰加到主機，不用自己執行 `ssh-keygen`、`ssh-keyscan`。私鑰由 uran 產生，不經過瀏覽器。能登入 WebUI 的人因此可以放行 SSH 主機；抓指紋時 uran 會從你的電腦連到你填的主機
- `uran ssh list` 多一欄：要加進主機 `authorized_keys` 的公鑰
- Agent 可以用 `notify_user` 發瀏覽器通知：你要求時、長工作做完或卡住時跳出，點了開啟那段對話。在「設定 → 一般」開啟「Agent 通知」後生效 (預設關)，可改成不顯示內容；頁面關閉或登出後收不到，改列在鈴鐺。每個 Agent 每小時最多 10 則，可在 Agent 頁關閉
- 開著瀏覽器通知的分頁在背景登入到期時，發最後一則「已登出，重新登入前收不到通知」
- Agent 改完設定時通知你：「讓 Agent 修改」結束、等你檢視時，以及 Agent 以 `tune_self` 改了自己的設定時，列在鈴鐺，開著「核准通知」時另由瀏覽器通知
- `read_reports` 列出 MR 最新 pipeline 失敗的 job 與原因，前 3 個附最後 40 行 log；帶 `job` 讀單一 job 最後 300 行。CI 設定錯誤 (`yaml_errors`) 也會列出
- 設定 `web.background_minutes` (預設 10 分鐘，0 為不停止)：回合已回答完、但背景指令一直沒結束而卡在進行中時，閒置超過時間就停止這些指令、正常結束回合，並在對話與鈴鐺列出停了什麼。以 `uran-bg` 啟動的程式不受影響
- pip 顯示 `No matching distribution found` 而其實是被套件白名單拒絕時，agent 會收到拒絕的原因與申請方式
- WebUI 的系統頁與設定頁可以「套用並重啟」，改設定後不必再到終端機執行 `uran start`：預設等執行中的回合結束，也可立即重啟或取消。**放寬**：存檔的放寬設定 (例如 `gitlab.*`) 按下後就生效；`workspace`、`gitlab.url` 仍要 `uran confirm`
- `auto_restart` (預設關閉，開啟要 `--yes`)：改設定 2 分鐘後，沒有執行中的回合與 session 時自動重啟；會重建 image、服務或環境容器的變更不自動進行
- `uran update claude` 與 WebUI 版本頁的「更新」：只更新 agent image 內的 Claude Code，不用整個重建；開著的 session 不中斷，結束後換上
- 每天檢查 Claude Code 與 uran 的新版，在鈴鐺、版本頁、`uran start`、`uran agent` 通知，不自動更新；`uran update` 立即查詢。主機因此每天連一次 `github.com`，`uran config set updates.check false` 關閉
- 內建 `uran` Skill：Agent 可以回答 uran 的用法、協助調整設定、排除故障、起草回報與降低用量；附同版本的使用文件，agent 改不了
- MCP tool `uran_info`：Agent 查自己 Environment 的白名單、服務狀態與已改過的設定
- MCP tool `propose_setting`：Agent 提出一項設定變更或允許一個網域，你核准後由 uran 寫入。監督 Agent 的設定、權限、秘密與其他 Agent 不能提出；主對話不能代核准
- 每個環境可以選環境元件：Node.js、Python、Rust、.NET SDK 的版本，可複選多個版本。檔案取自官方 container image 並固定 digest，不必重建 image，執行中的 session 直接可用；依 repo 的 `.nvmrc`、`.python-version`、`rust-toolchain.toml`、`global.json` 選用版本。在 WebUI 的環境頁或以 `uran env components` 設定
- Agent 可以用 `request_component` 申請環境元件，核准後自動安裝
- 待確認 (`docs/web/confirmations.md`)：Agent 可以 MCP tool `confirm_later` 把先做了、之後改得回來的決定記下來，不停下來等你；你在 WebUI 頂列「待確認」的側欄或 `uran confirmations` 逐筆同意、改成別的作法、之後再說。push、開 MR 的核准與 GitLab 的 merge 會列出還沒回答的 (只提醒，不擋)。每個 Agent 可用 `agents.<名稱>.confirm_later = false` 關閉
- 配額用完後自動續跑：WebUI 對話、Thread 與任務的回合因 5 小時或每週配額用完而中斷時，重置後 1 分鐘以同一個 session 續跑 (同一段對話最多 3 次)，任務不再被標為 failed；對話顯示續跑時間，可立即續跑或取消。以 `agents.<名稱>.quota_resume` (`auto`、`notify`、`off`) 設定，預設 `auto`
- MCP tool `resume_after_reset`：Agent 在配額用到 80% 以上時預約重置後續跑並留下交接；`usage_report` 帶 5 小時與每週配額 (`range: quota` 只回配額)
- `uran agent <名稱> --remote`：啟動 Claude Code 的 Remote Control server，用手機的 Claude app 對 Agent 開 session，並套用 Agent 的 Tool 權限、plugin 與模型。對話會存在 Anthropic 的伺服器

### Fixed
- WebUI 在 macOS 以觸控板點兩下 (或兩指縮放) 放大網頁時，版面不再變矮、跑版
- 永久轉送已滿時，核准 `request_forward` 不再變成「已拒絕」：Agent 申請時就被告知並列出佔用的 port；核准時才滿的維持待核准，停止一個後再核准
- 直接在 GitLab 上送出或刪除 bot 的 draft note 後，WebUI 的待處理不再一直顯示「MR 上有 N 則 bot 的 draft note 待送出」：每 2 分鐘與 GitLab 對齊，不必打開任務面板
- 模式為「執行並通知」的 Bash 規則，指令寫在 heredoc、`cd x && …` 之後或包裝指令內時沒有通知；改為執行前拆開比對，指令失敗也通知
- 修正 uid 不是 1000 的主機 (macOS 通常是 501) 以 `uran ssh add` 加入 SSH key 後，`uran start` 建置 agent image 失敗 (`groupadd` 的 exit status 4)
- 修正有 SELinux 的主機 (含 macOS 的 Podman machine) 上，agent 連不到簽章容器的 socket，SSH 無法登入
- 對話：Agent 平行執行 tool 時，第二個以後的權限詢問沒有顯示就被拒絕
- agent 容器的設定檢查偶爾因主機忙碌而失敗時，不再當成設定不符而移除容器、中斷任務或拒絕開始：先再檢查幾次，仍不符才重建
- 設定檢查的錯誤分開說明「檔案讀不到 (可能在主機上被換掉)」與「檢查沒做成」，並附實際的錯誤 (例如 `Stale file handle`、逾時)
- 執行 uran 指令時，不再重設內容與權限都沒變的設定檔 (包含掛載在執行中容器的)
- 啟動一個 Environment 的容器時，不再連帶重建其他服務 (執行中的 agent 因此出現 `ENOTFOUND miranda`、`ECONNREFUSED`)
- core daemon 重啟時，agent 的 MCP 呼叫先等它恢復 (最多 45 秒) 再送出；仍連不上或中途斷線時說明原因與接下來怎麼做
- 對話、Thread 又有步驟進度：Claude Code 2.1.233 起對新的模型預設不提供 `TaskCreate`、`TaskUpdate`，uran 改為打開。不要時在 Agent 的 `disabled_tools` 關掉
- core daemon 暫時沒連線時，`spawn_thread` 等 tool 不再從清單消失

### Changed
- 內建給 Agent 的規則加上 Python 的執行方式：用檔案、`-c` 或 `-m`，不用每次都會通知你的 `python3 -`
- 對話與 Thread 不再因紀錄大小中斷：紀錄滿 16 MiB 時自動換新的檔案，同一段對話一直接著用；先前達到上限的對話升級後也能接著用。每段保留最近約 256 MiB，更舊的紀錄刪除，畫面開頭會說明
- 對話的圖片滿 64 MiB 後不再停止保存：保留最近約 32 到 64 MiB，更早的顯示「圖片已清除」
- 開啟長對話先讀最新的內容 (最多 2000 個事件)，更早的按「讀取更早的內容」再讀，開啟時間不再隨對話變長
- 核准頁的卡片精簡：標題直接寫要做什麼，風險標籤放最前面，顏色只用來分風險 (高為紅、中為琥珀)，按鈕改為中性色；警告移到按鈕旁，風險原因與補充說明 (含「加到全域清單」) 移到標題後的 ⓘ；Force push 寫在標題；Agent 寫的內容加底色；說明與警告改為口語，寫出核准後會怎樣；原文移到已處理的展開後
- Agent 一則訊息裡有好幾個同一種、要核准的操作 (例如好幾則留言) 時，先全部送出請求再等你，不再核准一個才出現下一個
- Agent 的選擇題分成好幾次呼叫時合併成一張，一次答完再送出；給 Agent 的規則也要求一次問完
- Environment 的容器要等 session 結束才能重建，或暫時起不來時，送出的訊息、Thread、喚醒與排程不再失敗或丟棄：留著並通知一次，可以用時自動開始
- `uran start` 只重建設定改變的服務。只換了 uran 的版本而仍有回合執行中時，服務沿用舊版，回合結束後再執行 `uran start` 才換，不中斷執行中 agent 的連線
- `draft_issue` 另外擋下設定中的 GitLab 專案與群組、私有 registry、白名單網域、Agent 與 Environment 名稱，並說明擋到哪一個
- 每個 Environment 的永久轉送上限由 8 個調高為 16 個。超過 8 個後不能降回舊版 (舊版讀不了設定)
- Agent 內建的 Node.js 由 22 升級為 26 (目前的 LTS)
- agent image 內建 `gcc`、`libc6-dev`、`libatomic1`
- WebUI 各頁精簡：說明段落收進欄位或標題旁的 ⓘ 並改寫，先寫做什麼與預設；拿掉頁面標題的圖示、只有一頁時的換頁鈕、「沒有變更」。工作模式的三張說明卡與 Agent 頁模式卡的說明也改成 ⓘ
- WebUI 設定頁儲存要重啟的設定後，只以上方的「套用並重啟」橫幅提示一次，不再另外列一行

### Security
- 在 WebUI 對話或 Thread 中以 `claim_task` 接手不受信任的任務後，那段對話與它開的 Thread 一律視為不受信任：主對話不能代它核准，它也不能指揮 Thread、互傳訊息、設定排程、交接檔案或提出設定變更
- `read_mr`、`mr_versions` 的 diff、`search_code`、`read_reports` 的憑證改為 `[redacted: 類別]`，並以 `redacted` 列出檔案:行與類別，agent 仍能指出哪裡有金鑰；主機稽核也記下位置。涵蓋 token、私鑰、JWT、網址與連線字串中的密碼、名稱像密碼的欄位；屬於輔助措施，見 `docs/security.md`

## [0.6.1] - 2026-12-23

### 升級注意
- 0.6.0 沒有發 Release：從 0.5.0 升級時，[0.6.0 的升級注意](https://github.com/puckwang/uran/blob/v0.6.1/CHANGELOG.md#060---2026-12-23)全部適用，重點如下
- **放寬**：沒有自己設定過「代你核准」的 Agent，開著指揮時主對話可以代你核准的範圍變大 (force push、套件、改 Claude 設定以外全部，含 Bash、Edit 等權限詢問；仍只限 Opus、30 秒後才生效並通知你)。要維持原本的範圍，在 Agent 頁只留「留言」「改 CI 檔」「開 MR」
- `settings.toml` 與 `tasks.db` 都有遷移，不支援降回 0.5.0；升級時自動備份，退回的步驟見 0.6.0 的升級注意
- 升級後第一次 `uran start` 會重建服務的 image 與容器；還在等你決定的 `create_mr` 與 `comment` 核准會失效
- 有些指令與 Bash 規則的行為不相容，腳本或 CI 有用到時要調整，見 0.6.0 標示「不相容」的條目

### Changed
- 每段對話 (含 Thread) 的紀錄上限由 16 MiB 調高為 64 MiB：先前出現「這段對話已達大小上限」或因此標為失敗的對話，升級後可以直接送出下一句。所有對話合計仍為 2 GiB，超過時由最舊的開始刪除

## [0.6.0] - 2026-12-23

### 升級注意
- **放寬**：沒有自己設定過「代你核准」的 Agent，開著指揮時主對話可以代你核准的範圍變大：除了 force push、套件、改 Claude 設定以外全部，含 Bash、Edit 等權限詢問。仍只限 Opus、30 秒後才生效並通知你；要維持原本的範圍，在 Agent 頁只留「留言」「改 CI 檔」「開 MR」
- `settings.toml` 與 `tasks.db` 都有遷移，不支援降回 0.5.0。升級時自動備份 (`~/.uran/settings.toml.bak-<毫秒>`、`~/.uran/state/tasks.db.bak-<版本>`)；想多一份保險就在升級前 `uran stop`，自己複製整個 `~/.uran`
- 要退回 0.5.0：`uran stop`，用這兩個備份取代 `settings.toml` 與 `tasks.db`，刪除 `tasks.db-wal`、`tasks.db-shm`，再換回 v0.5.0 Release 的 binary (Homebrew 的 tap 只有最新版)。升級後新增的任務、核准與設定不會保留，詳見 `docs/configuration.md` 的「設定遷移」
- 升級後第一次 `uran start` 會重建服務的 image 與容器，進行中的套件下載會中斷
- 升級當下還在等你決定的 `create_mr` 與 `comment` 核准會失效，agent 要重新請求
- 腳本或 CI 有用到下列指令時要調整：`uran env claude <名稱> review --apply`、`uran network remove`、`uran config set engine`、省略名稱的 `uran agent`，見下方標示「不相容」的條目
- 以 `uran permission` 設過的規則有改名時自動換成新名稱，模式不變 (見 `docs/configuration.md` 的 `2026122201_rule_names`)
- shell 曾設 `COMPOSE_PROJECT_NAME` 的人：compose 專案名稱固定為 `uran`，舊專案的容器與 volume (選用的 db、稽核紀錄) 不會搬移，要自己移轉或刪除
- repo 的歷史有宣告 UTF-8 以外 `encoding` 的 commit 時，含這類新 commit 的 push 每次都要你核准；先改寫成 UTF-8 就不需要

### Security
- **不相容**：push 的秘密掃描改讀原始的 commit 內容；宣告 UTF-8 以外的 `encoding` 或 header 無法解讀的 commit 每次都要你核准 (`auto` 與主對話不能代替)，不再有內容掃不到就推上去
- `list_agents` 不再列出 WebUI 對話的 session id，同一個環境的 agent 不能直接拿它冒用主對話
- push 的秘密掃描也檢查檔案路徑與新分支名稱中已設定的秘密
- agent 送出的 GitLab 留言、MR 標題與描述，含 key 形狀 (`glpat-`、`ghp_`、`AKIA`、私鑰等) 時拒絕；以前只檢查 `sk-ant-`。你在 WebUI 寫的 (含編輯過的回覆) 改為警告並指出位置，確認後可送；已設定的秘密一律拒絕。`gitlab.push_key_shapes = notify` 只影響 push
- GitLab 留言清洗補上以編碼、連結目的地或方括號語法寫的 mention、跨專案引用與 GitLab 網址 (`docs/a.md#1-intro` 這類相對連結會變成純文字)；agent 開 MR 的標題也依 `gitlab.comment_filters` 清洗，`draft_issue` 的秘密檢查也看編碼過的內容
- **不相容**：Bash 規則改依 bash 的語法解析指令，原本比對不到的寫法也會套用 deny、詢問規則：
    - 換順序、合併或縮寫的選項，包裝指令與選項內的指令，heredoc、由 stdin 或 `xargs` 補上的指令，`uran-bg start` 之後的指令
    - 一律詢問：`git -c` 的 alias、放行後的 `sftp` (可由輸入執行本機指令)，以及指令名稱或子指令來自變數的寫法
    - 執行並通知：定義看得懂的 `alias`、`hash -p`、`git -c include.path`，內容與之後的使用仍照其他規則；名稱、內容或路徑看不懂，或重複定義成不同內容時詢問。以 `permissions.redefine` 改成詢問或拒絕
    - 一律拒絕：以 `git -c` 改變 push 的目的地或內容
- **不相容**：指令臨時換套件來源時先詢問：`npx`、`yarn`、`uvx` 換 registry 或 index，另一份 npm、pip、uv、NuGet 設定檔，`UV_EXTRA_INDEX_URL`，`--find-links` 網址。不受信任的任務沒有人能回答，等於拒絕。以 `permissions.package_source` 改成拒絕或放寬；`npm --registry` 等原本就拒絕的不變
- **不相容**：managed-settings 新增 deny：pnpm 與 yarn 的登入和改 registry，`uv publish`，`curl --json` 與 wget 的上傳選項，以及其他印出環境變數的寫法。可在權限設定放寬
- 核准只屬於請求它的對話、任務與專案：別的對話不能用掉 Thread 的核准或以 Thread 的任務提問，`create_mr` 的核准不能用來在別的專案開 MR；核准摘要列出專案、目標分支與描述
- `push`、`create_mr`、`mr_update` 帶其他專案的任務時，以及送出已核准的回覆前，都重查專案是否仍在 GitLab 範圍內
- 排除專案、縮小範圍、停用 GitLab，以及把 `gitlab.read_mr_out_of_scope` 改為 `deny`，存檔後在 WebUI 的 GitLab 頁、加入 skill 與已核准的讀取都立即生效
- `transfer_task` 與沒帶任務的 `push` 等待容器的 API key 檢查時，途中收緊的設定立即生效
- 沒開任務佇列的 Agent 不能以 `request_related_mrs` 接手未指派的任務；申請套件後環境的 `packages_mode` 改變時，核准不再套用到不同的範圍
- 停止 Thread 或請求的回合結束後，主對話先前排定的代核准不再生效；代核准時主對話收到完整的請求內容
- 給主對話的通知中，Thread 的標題與回報摘要也逐行標為資料，不能冒充 uran 的說明
- WebUI 核准：摘要認不得格式 (agent 可在 MR 描述放入分隔文字造成)，以及由看板、總覽核准只有一行摘要的請求，都要先看過全文才能核准
- WebUI 的權限詢問已回答或逾時後，再選「允許 1 小時」「這段對話都允許」「永久允許」不再放寬規則
- `checkout`、`fetch_discussion`、`read_threads` 不再提供 Issue 的 internal note 給 agent (觸發的討論串是 internal 時保留)；任務建立後才改成機密的 Issue 拒絕讀取
- `uran claude add`、`uran agent --edit-claude`：skill 與 command 內文會執行的指令、`settings.json` 的 `autoMode` 與狀態列指令，以及 plugin 的背景 monitor、`bin/`、hook module，都標示為會執行程式或放寬權限；plugin 有這類內容時要輸入來源的 repo 才能加入
- 私有 registry 的上游拒絕指向其他環境的服務、uran 的容器與 agent 網段；建置前的 base image 鎖定檢查補上拆行、引號與反斜線的寫法
- 一個環境或一段刻意構造的 GitLab 內容不再能拖垮共用的服務：portia、miranda、oberon 有連線數、逾時、回應大小與記憶體上限
- 稽核：agent 取的分支名稱不再能蓋掉 GitLab 操作的結果、op 與任務編號；套件請求補上客戶端提早斷線與重建時中斷的下載
- 選用的 db：agent 的帳號不能再連 `template1` (只對新建立的 volume 生效)

### Added
- `gitlab.push_ci_merge_base`：指定專案的 push 改以和預設分支的 merge base 比對是否改到 CI，別人之後在預設分支改的 CI 不再需要核准；分支自己改過的 CI 在併入時被換回預設分支的版本仍要核准；核准摘要寫出比對的基準。預設空 (照舊)，增加專案是放寬
- `gitlab.push_merge_own_only`：指定專案的 push 不掃 merge 進來、已在 GitLab 上的內容 (秘密與 LFS)，merge commit 只查與每個 parent 都不同的部分。預設空 (照舊全掃)，增加專案是放寬
- GitLab 的群組與專案路徑可以有 `.` 開頭的區段 (`group/.github`)；agent 資料夾中的預設路徑在這種區段前加 `-`
- 排程 (`docs/web/schedules.md`)：WebUI 的「排程」頁與 `uran schedule` 依 cron 定期開一段對話交給 Agent；可接續同一段對話、錯過時補跑一次
- Agent 可以 MCP tool `schedule` 約好幾分鐘後繼續這段對話或 Thread (例如等 pipeline)，次數上限為 `web.self_wakes` (預設 20，你回覆後重新計算)；也可以提出定期排程，預設等你啟用，可用 `uran permission set schedule notify --yes` 改為立即生效並通知
- 網路白名單可放行指定 port 的 TCP 連線：`uran network allow db.example.com:5432 --yes`，環境的 `domains` 與 WebUI 也可以；可用內部名稱與區域網路的 IPv4，容器內以 `uran-connect` 給不支援 proxy 的程式使用。移除或暫停時重建 egress，立即切斷既有連線
- `uran ssh add|list|remove`：agent 可用 SSH 登入指定的帳號與主機，但讀不到私鑰；有金鑰後 `ssh` 指令預設執行並通知，可調整
- 主對話可以看 Thread 的執行歷程：每一步的 tool、輸入、成敗與單一步驟的完整結果 (`read_thread` 的 `view: steps`、`step`)，包含 Thread 再開的 Thread
- Agent 頁可以調整 Thread 的數量：一段對話未封存的、同時進行的，整棵樹同時進行的，以及每小時的喚醒；預設不變 (20、4、8、12)
- 主對話可以代你核准的請求改成全部可逐項勾選，新增 push 的各種原因、套件、MR 的 approve、任意留言，以及 Bash、Edit 等權限詢問。可代核准的模型、等待時間、每回合筆數也能調，並可讓 Thread 代核准它開的 Thread
- Thread 可以直接互傳訊息 (`list_peers`、`send_peer`、`read_peers`)，不必經過主對話；預設關閉，在 Agent 頁開啟
- `uran task show <id>`：任務的內文、結果與最近的事件；`uran task requeue --agent <名稱>`：送回佇列時同時指定 Agent
- `uran package upstream public-redirect` 與 WebUI 私有 registry 的「轉向公有時查下一個」：私有 registry 把套件 redirect 到公有 registry 時 (例如 GitLab 的 package forwarding)，可改查下一個上游。以 registry 為單位，預設仍拒絕，開啟前說明同名套件頂替的風險
- `uran agent <名稱> --parallel`、`--subagent-model`、`--compact`；`uran forward --env <名稱>`：轉送其他環境的容器；容器的 port 沒有程式 listen 時印出提示
- `uran audit --section requests --json` 的 `requests_total`：區間內全部 API 請求的金額與 token 合計，不受 `--limit` 限制
- `permissions.redefine`、`permissions.package_source`：以 `uran config set` 或 WebUI 的「設定 → 權限」一次設定一組 Bash 規則的模式
- `uran claude add` 與 WebUI 可指定放了多個 Skill 的資料夾 (例如整個 repo 或 `skills/`)：預覽列出每個 Skill，一次全部加入，之後各自更新
- Skill 與 plugin 可帶圖片、PDF、字型等二進位檔；uran 無法顯示內容，加入前要輸入來源的 repo
- `uran-sinks` 新增 Python 的 `config`、`crypto`、`xss` 類別 (例如 `verify=False`、`hashlib.md5`、`mark_safe`)，並列出沒有規則、因此沒有掃描的語言 (例如 Go、Java) 與檔案數
- WebUI 的 GitLab 詳細與 Pipelines 分頁可重新整理，GitLab 還在檢查能不能 merge 時自動更新；分頁寫進網址，重新整理與分享連結後保留
- WebUI 的 GitLab 卡片可點專案、label、作者篩選，卡片與詳細可用 ☆ 追蹤；由 Issue 建立 MR 後附上 MR 的連結
- WebUI 任務頁的狀態篩選加「要我處理」「處理中」「失敗」，流程列各自連到對應的篩選
- WebUI 對話往上看時右下角顯示「回到最新」，有新內容或等你回答時標出
- WebUI 用量分析可勾選多個 session 比較
- WebUI 的待處理 (鈴鐺) 列出 24 小時內未讀的重要通知，例如 push 含秘密、批次分派暫停
- WebUI 待核准的請求由主對話代為核准時顯示 30 秒倒數，可在卡片上取消；到期沒有生效時通知你自己決定，已處理的核准標出由誰決定
- WebUI 的 GitLab 清單新增篩選：Assignee、Reviewer、Milestone、目標分支、Draft、最近幾天內更新，label 與作者也可以直接輸入；可依更新或建立時間排序
- WebUI 設定 GitLab 的 Milestone 改成從清單選 (含上層群組的)，不用再查 id；「更多篩選」的 Milestone 也會列出可選的標題
- WebUI 對話顯示 Agent 讀到的圖片 (例如截圖)：預設按了才讀取，「⋯」選單可改為自動顯示；圖片存在主機的 `~/.uran/state/chats`，以 `web.chat_images` 關閉

### Changed
- WebUI 對話關閉 Claude Code 內建的 `CronCreate`、`CronDelete`、`CronList`、`ScheduleWakeup`，改用 `schedule`：內建的在回合結束後不會觸發。`uran agent` 不受影響

#### CLI 與 daemon
- **不相容**：`uran env claude <名稱> review` 顯示與現況的差異和有風險的變更；改到 hook、權限等時，`--apply` 要加 `--yes`
- **不相容**：`uran network remove` 拒絕移除 Claude Code 必要的網域 (`api.anthropic.com`、`platform.claude.com`)，與暫停相同；移除的網域仍被萬用項目允許時列出是哪一筆，`uran network allow` 遇到暫停中的網域時說明要恢復
- **不相容**：`uran agent` 省略名稱時，沒有 `main` 而有 `default` 就用 `default`，不再另外建立 `main`
- **不相容**：舊的容器引擎上還有 uran 的容器時，`uran config set engine` 拒絕，先執行 `uran down`；`engine = auto` 沿用上次啟動的容器引擎，直到 `uran down`，不再因 Podman 後來啟動而在另一個引擎多啟動一份服務；引擎改變時重啟 daemon
- **不相容**：compose 專案名稱固定為 `uran`，不再受 shell 的 `COMPOSE_PROJECT_NAME`、`COMPOSE_PROFILES`、`COMPOSE_FILE` 影響
- 換版本後的 `uran start`、`uran agent` 不再中斷執行中的對話與 Thread，改為延後重啟 daemon，並在 `uran status` 標示要再執行 `uran start`；設定改變而必須中斷時列出回合數
- `uran status` 顯示 portia 的健康狀態、WebUI 的網址或沒有啟動的原因、待核准與等你回答的提問數量；WebUI 沒有啟動時 `uran start` 也警告原因
- `uran config set`、`uran env set`、`uran permission set` 依實際情況說明何時生效、放寬了什麼；值不合格時說明規則與是哪一項，`db`、`network`、`package` 等鍵提示該用的指令
- 設定少於 8 個字元的秘密時警告它不會被遮蔽與比對；`uran secret unset` 說明移除後的影響，更換或移除使用中的資料庫密碼時警告
- `uran claude update` 在來源沒有變更時直接結束；`uran approval approve`、`deny` 說明核准為何不能決定 (已決定、已用掉、逾期、任務已取消)
- 允許網域與套件、放寬權限模式、改 registry 上游等放寬在稽核都記 `loosening`，CLI 與 WebUI 一致；`uran claude add`、`update`、`remove` 也寫入稽核
- 各服務的容器 log 有大小上限 (每個檔案 10 MB，保留 3 個)
- Claude 設定的上限提高：目錄 8 層改為 16 層，1024 個檔案改為 4096 個，`skills/`、`plugins/` 單檔 256 KiB 改為 8 MiB；新增總計 64 MiB 的上限

#### 任務、核准與 GitLab
- 需要核准的長留言與 MR 描述不再只看得到開頭：摘要寫明只顯示多少，核准前以 WebUI 的「看全文後核准」或 `uran approval show <id>` 看全文，內容和送出的完全相同；程式碼行的留言在核准摘要列出 `檔案:行`
- **不相容**：agent 的 `review` 做 approve、unapprove 時不能帶說明，改用 `comment` 另外留言；以前說明會默默丟掉
- 每個 agent 最多 20 筆等待中的核准，同一種操作最多 3 筆，超過時拒絕；可依 Agent 調整 (`uran agent <名稱> --pending-approvals`、`--pending-per-action` 或 WebUI 的 Agent 頁，調高需確認)；WebUI 一定列出所有等待中的核准
- 任務完成、失敗或轉移時，還沒執行的 GitLab 操作、轉移等核准一併失效，不再等你核准了卻不會執行
- 已核准的 GitLab 操作確定沒有送出時 (oberon 未連線、限流等) 不再用掉核准
- 任務送回佇列時清掉指定的 Agent 並說明原本是誰，「交給其他 Agent」不再因此失敗
- 批次分派：Agent 連續 2 次很快以錯誤結束 (例如配額用完) 時暫停它的佇列並通知，不再把整批任務標為 failed；失敗的任務附上 Agent 回報的原因 (例如 usage limit)
- 指派或批次分派的任務因 GitLab 暫時讀不到等原因開始不了時持續重試，約 30 分鐘後才取消或移出佇列，並通知原因；以前讀不到時立即取消
- push 只從 GitLab 下載 mirror 沒有的物件，大 repo 不再因 oberon 的暫存區 (2 GB) 不足而失敗；被秘密或 LFS 檢查擋下時，標示位置在 merge commit 並說明改用 rebase
- 別人從 fork 開了同名分支的 MR 時，不再擋住 uran 對自己專案分支的 push 與開 MR；GitLab 沒有給來源專案時仍拒絕
- clone、push 與其他 GitLab 請求分開計數，每個 agent 也有上限：一個 agent 同時處理多個 repo 時，不再讓其他 agent 的操作立即失敗
- 標題 (WebUI 改標題、由 Issue 開 MR、agent 的 `create_mr`) 上限改為 255 個字元，同 GitLab；`create_mr` 超過時拒絕，不再截斷
- 核准的內容改成好讀的版面：警告放最前面，標題、分支、commit、CI 檔案等分成欄位，留言與描述框起來並保留換行；隨時可展開原文

#### WebUI
- 設定、Agent、環境與 Claude 檔案，以及內容改過的對話框，在換頁、登出、關閉或重新整理前都先確認；以前只有設定的左側選單會問
- 儲存設定、Agent、環境與 GitLab 的標題、描述時，同一欄位已在別處改過就先列出兩邊的值再確認，不再直接蓋掉
- 放寬前先確認：環境新增含子網域或 `*` 的項目、改成也用全域白名單、Agent 換到較寬的環境；移除網路與套件白名單的項目也先確認
- 「指派給 Agent」預設立即開始，並記住上次選的 Agent；建立任務後顯示編號與連結
- 不受信任的任務可以從 WebUI 開始：列出來源，勾選確認後才開始；以前一律失敗
- 「核准」與「拒絕」的順序各處統一，拒絕在前；核准的剩餘時間自動倒數，剩不到 10 分鐘時標色，已處理的核准可展開全文
- 等你回答的對話與 Thread 排在最前並標「等你」，主對話收合時也標出底下有 Thread 在等你；執行中的對話、對話清單與 Thread 每 3 秒更新，不再最久慢 10 秒
- 已封存的對話在輸入框位置顯示「取消封存」；停止與封存前寫明任務與排入訊息的後果，停止後顯示「已由你停止」
- GitLab 搜尋在停止輸入後才查；操作送出中停用其他按鈕；「變更」分頁使用整個面板的寬度；Issue 設為機密後關閉面板並通知
- 永久轉送還沒開始時顯示原因 (例如主機 port 被其他程式占用)，`daemon.log` 不再每 30 秒重複記錄
- 對話的右分割讓主對話至少留 480 px，平板開著左側導覽時點 Thread 開成整頁；手機的按鈕點擊區至少 44 px，任務頁的流程收成一行摘要 (可展開)
- 用詞統一為「環境」與「不受信任」；任務、事件、稽核、GitLab 操作與常見的錯誤訊息改以中文顯示並說明下一步；對外寫入 GitLab 的核准標為中風險；瀏覽器分頁標題加上目前的設定區、Agent、環境或對話
- WebUI 對話中 Agent 只是表示收到時 (例如「收到 👍」) 只在你的訊息上標表情，不另外顯示一則
- 對話送出後離開輸入框 (手機收起鍵盤)，不再跳「已送出」的通知；送出失敗時回到輸入框
- GitLab 的 MR、Issue 一律以完整參照 (`group/project!12`) 顯示與連結，包含任務標題、核准摘要與詳細的標題；對話中只有 `!12`、`#3` 時不再猜專案，避免連到錯的專案

### Fixed

#### WebUI
- 表格、設定頁、對話框與任務面板在手機、平板與較窄的視窗不再超出畫面、被裁切或把文字拆成直排；深色主題與 Windows 高對比模式的按鈕、開關與選取狀態看得清楚
- 鍵盤與螢幕閱讀器：操作後焦點不再掉回頁首，Esc 一次只關一層，GitLab 分頁列可用方向鍵切換且不再攔下 Alt+←→、Cmd+←→，對話中新的回覆會讀出，內容的標題不再打亂頁面的標題階層
- 清單、設定、Secret、環境的 port 與轉送、總覽的 widget 讀取中或讀取失敗時，不再顯示成沒有資料、沒有設定或未勾選，可重試
- 沒有連上 core、逾時、內容太大等錯誤說明能不能重試；對話框送出中關閉後才失敗時顯示錯誤；程式例外不再讓整個畫面空白
- session 到期後以同一個帳號重新登入，未儲存的修改與草稿還在，其他停在登入畫面的分頁一併恢復；期間不顯示頁面內容，輸入中的秘密立即清除，登出或換帳號時全部清除
- 編輯環境、Agent、`CLAUDE.md` 或 `settings.json` 時，背景更新或別處的修改不再蓋掉還沒儲存的內容，存完馬上接著編輯也不再誤報檔案被改過；儲存時不再把別處剛改的其他欄位改回舊值；新增環境時輸入既有的名稱也不再蓋掉那個環境
- 設定與 Agent 頁：取消待確認的變更不再清掉同頁其他未儲存的修改；其他區塊的欄位有錯時切到出錯的區塊；學習模式的剩餘時間與狀態會更新；環境停止時說明 CLAUDE.md 為何不能編輯；取消取得 Claude 項目後，下一次「新增」不再出現已取消的預覽
- 系統頁「套用」：等待中的環境不再因一次查詢失敗而被忘記，一個環境重建失敗時繼續其他的並說明是哪個；CPU 用量不再因第一次查詢失敗而一直空白；改 `agent.git_discard`、`agent.audit_source` 後，系統頁列出要套用的環境，套用後生效；儲存 GitLab 設定後寫明收緊的立即生效，不再說都要 `uran start`
- 網路白名單：加入暫停中的網域、移除後仍被其他項目允許、一鍵允許後環境仍會擋時，說明原因並連到處理的頁面，不再顯示「已允許」；批次移除中途失敗時說明移除了哪些；主機停用 IPv6 或一個環境沒有回應時，仍列出 listen 的 port
- 用量分析：頁面可以捲動；篩選套用到「依模型」、趨勢與匯出，換期間後不再以看不到的條件篩選；超過 200 個 session 時合計仍含全部並標示
- 稽核頁：agent 與 daemon 自己做的變更不再標成 CLI；可搜尋 emoji，事件可用中文名稱篩選，沒有值的欄位不再顯示 `null`；舊任務的「稽核」連結預設查 90 天
- 總覽的處理序列與頂列、任務頁的「處理中」漏了 Thread 的任務，以及在對話或 `uran agent` 的 session 中接手的任務；現在每個未結束的任務都會出現並標出狀態。在對話 (含 Thread) 中處理的任務，兩個回合之間不再被標成「卡住」
- 總覽：不屬於任務的待核准連到核准頁；撤銷的核准不再一直標「等待核准」或算成逾期，「核准平均」不計入自動核准；核准或拒絕後數量立即更新
- 總覽的安全事件與 GitLab 操作讀不到稽核時標示出來，不再顯示為沒有事件；安全事件補上超過每分鐘上限的登入失敗；轉送顯示正確的容器 port
- 分頁在背景時，標題的待核准數會更新，點通知開啟核准頁；瀏覽器不能發通知時說明原因；貼上不是 NFC 的文字 (macOS 檔名、PDF) 不再被拒絕，送出前自動轉換
- 核准頁連按兩下「核准」不再連下一筆一起核准；篩選的類型或 Agent 處理完後，不再隱藏其他待核准
- 寫入逾時但之後完成時，畫面在完成時立即更新；核准與取消任務不再因總覽讀取慢而變慢；重新連線後，在網頁設定的新秘密仍會遮蔽
- GitLab 頁設定 Labels 與 Milestone 的清單不再縮成一個字寬；「更多篩選」的 Milestone 取自目前列表上的專案，名稱含全形逗號的 label 不再被拆成兩個
- Agent 頁有超出範圍的數字時，在其他區塊按「儲存」不再沒有反應，改為切回那個欄位並說明；放寬確認補上刪除遠端分支與換套件來源
- 排程頁：開始不了的那一次不再連到更早的對話；啟用 Agent 提出的排程前，多行內容照原樣分行
- 核准頁的通知：Agent 取的標題或內容不能再讓代核准看起來像「喚醒無法開始」

#### 對話與 Thread
- 開啟內容多的對話或 Thread 不再出現「the result is too large」：事件依大小分頁，畫面自動接著讀完
- Agent 使用 subagent 或並行呼叫 tool 時，結果不再接到別的呼叫，subagent 的文字不再當成 Agent 的回覆
- 輸入框、任務回答、GitLab 留言與回覆的草稿換頁後還在 (含「internal note」的勾選)；送出期間接著打的字不再被清掉
- 往上看時新訊息不再換掉正在看的內容，停在底部時最新內容不再被遮住；5000 筆事件的對話載入由約 3.5 秒降為約 0.6 秒
- 左側清單：多個視窗的未讀標記同步，「已封存」列出全部，篩選的 Agent 刪除或改名後清單不再是空的
- 按「停止」後，先前排入的訊息不再自動送出；回合剛開始時按「停止」也有效
- 排入的訊息不再遺失：與主對話排入的一句同時存在時都保留，開始不了或太長而截斷時在對話中說明，原文可複製
- Thread 的下一句已排入、還在啟動時不能封存；任務已取消的 Thread 收到訊息時說明要先重新開啟任務；中間層的 Thread 顯示自己開的 Thread
- 權限詢問：同時有兩個時，已允許的不再被當成拒絕；與 core 的連線短暫中斷不再直接判為拒絕；詢問與自動允許的編輯寫明檔案、依據的規則與實際行為
- 兩張提問卡片的選擇互不影響，Safari 以輸入法選字的 Enter 不再送出「其他」的回答；markdown 表格可左右捲動並依設定對齊，複製程式碼不再多帶結尾的換行
- 新增對話：送出後馬上再開時輸入框不再停用，期間離開不再被拉回，改以通知附連結；沒有 Agent 或讀取失敗時顯示原因，不再一直載入中
- 已回答的提問不再讓回合結束後多跑一個回合；核准後的自動接續不再重新命名對話，也不再讓 Agent 以錯誤的參數重新呼叫 tool
- 一個環境等容器啟動時，不再擋住其他環境的 Thread、代核准、任務取消與其他 Agent 的 tool；同時送出兩段對話時，剛啟動的容器不再被重建；回合異常結束時先停止容器內的 claude，下一句不會與它同時改檔
- Thread 的 clone 失敗後，任務不再綁在那個專案；Thread 內的 `link_repo` 不再留下沒有結束的 repo 任務；回報 `review_ready` 後又回報 `blocked` 時不再進入待審查
- 對話的事件檔寫入失敗後，下一筆事件不再一起遺失；以舊的 `tasks.db` 備份還原後看得到之後的訊息；Agent 改名失敗或刪除時設定存檔失敗，不再把它的對話全部封存
- 開啟長的對話時直接停在最新的內容，不再從最上面一路捲到最下面
- 粗體、刪除線以全形標點結尾並緊接文字時 (例如 `**Major：**內容`) 正確顯示

#### 任務與核准
- 立即開始、指派、批次分派、交給其他 Agent 只列開著任務佇列的 Agent，都沒開時說明原因；任務頁顯示排隊中的任務指派給誰、在等什麼；「立即開始」不能再接續在 Thread 上而蓋掉 Thread 自己的任務
- 同一個 MR、Issue 不再有兩個進行中的任務：由 `uran task add` 或 WebUI 建立的也算，GitLab 上的新觸發併入它，並顯示在 GitLab 頁
- 任務取消後很快又重新開始時，舊的回合會停止，不再把新的執行標為 failed；重新排入後舊的提問作廢
- 任務回合不再因環境閒置停止而中斷，結束時資料庫忙碌也不再一直停在 claimed；失敗時記下真正的原因 (例如配額用完)，不再記成 `lost the agent process`
- 開始你建立的任務時，Agent 看得到內文；`list_tasks` 對自己處理中、你建立的任務附上 `body`
- 大 MR、任務鏈的核准中途中斷時任務不再一直保留；大 MR 的任務等你回答提問時，不再因提問或新 commit 而關閉；`gitlab.mr.large_mr = skip` 的略過通知不再重複留下
- Agent 改名或刪除後，指定給它的任務、批次分派與 `tune_self` 的每日次數跟著更新，不再留下沒有人能接的任務；`tune_self` 設成相同的值不再用掉次數
- 權限模式為 `notify`、`silent` 的套件、轉送、轉移核准後立即套用，套用完才回給 Agent；主對話請求的套件、轉送、提問核准不再綁到別段 Thread 的任務而跟著失效
- 等核准期間 daemon 重新啟動時，agent 接著等，不再遺失核准編號；重複送出同一個請求不再重複通知；已貼出的回覆在 daemon 重新啟動後不再顯示為被拒絕；留言等待核准期間有新的觸發時，核准後仍回在原本的討論串；`resolve_thread` 的核准摘要寫出是哪一個討論串
- 資料累積很多後，GitLab 通知檢查、鈴鐺、近期事件與 push 不再愈來愈慢，讀核准清單不再出現 `database is locked`；稽核寫不進去時，批次分派的任務留在佇列再試，不再離開佇列
- 核准頁的「通知」不能關閉；改為可關閉一則或「全部清除」
- 主對話代核准的內容很長時，倒數與「沒有自動核准」的時間不再算錯
- WebUI 的 GitLab 頁按上一頁由 MR 回到 Issue 時，清掉只有 MR 有的篩選，不再讀取失敗

#### GitLab
- 送出留言、開 MR、merge 等操作後逾時、中斷或回 5xx 時，說明可能已經生效並重讀，WebUI 與 agent 都不再因此重複送出；merge 已完成時不再顯示失敗
- agent 的 GitLab tool 在 GitLab 很慢時，不再先得到逾時而拿不到結果或核准
- 指派 reviewer 或 assignee 而 GitLab 沒有照做時 (例如 GitLab Free 只能有一位) 回報錯誤，不再顯示已更新；approve 被拒 (HTTP 401) 時說明可能是 bot 沒有核准資格
- `request_related_mrs` 處理途中任務被轉移、取消或設定收緊 (`claim` 權限、信任的使用者等) 時停止，不再繼續接手其餘的 MR；`gitlab.allow.claim` 關閉時同 `claim_task`，只能接手已指派給它的 MR 任務。`claim_task` 檢查容器的途中、`spawn_thread` 的 `target` 讀取途中收緊的設定同樣立即生效
- 狀態 label：核准被拒絕或逾期後不再停在 `agent::awaiting-approval`，轉移後回到 `agent::queued`，無法開始時標 `agent::needs-human`，重新開啟後再取消時標示已取消
- 輪詢不再因 bot 的 To-Do 有 commit 留言或群組層級的項目而整個失敗；`@bot.xxx` 這類別人的帳號不再被當成提到 bot
- label 觸發：重啟或重建 oberon 後，已處理過的項目不再佔用每小時 20 個的額度，也不再每輪重查；儲存設定不再讓等待穩定的 MR 重新等 10 分鐘
- 把群組範圍縮成子群組或其中的專案時，不再停住全部 GitLab 操作直到重啟；`gitlab.mr.comment_draft` 開啟後立即生效
- fork 的 MR (含 fork 已刪除或沒有共同祖先的) 不再讀取失敗，Pipelines 標示在 fork 執行；沒有 pipeline 或測試報告缺少 classname 時，`read_reports` 不再失敗或含糊
- diff 或留言很大的 MR 不再中斷連線，討論超過 500 個時保留最新的；比對逾時、沒有提供的 diff 與超過 100 個 job 都標示不完整
- MR 有新的 commit 後，再次以同樣的文字 `request_changes` 會貼出；你刪除 draft 留言後 agent 可以再留同樣的內容；重送而沒有貼出時告訴 agent
- 任務在不同專案開了相同編號的 MR 時，`mr_update` 要求指定 `project`；接手的相關 MR 可以留言；`gitlab.approval.push = "ask"` 時，已是最新的 push 不再回報錯誤
- 交給 agent 的 `CONTEXT.md`、`DISCUSSION.md` 依時間排序並一定含觸發的留言，code block 與表格保持完整；留言中的程式碼區塊與修改建議不再多一個空白
- checkout 途中 oberon 停止時不再留下缺檔的 repo；submodule 取得失敗時不再被 `git add -A` 從 repo 刪除，再次 `checkout`、`clone` 會補上；clone、checkout、push 失敗時指出原因 (分支名稱、檔名編碼、只差大小寫、排除的 Claude 設定等)；檔案很多的 repo 不再固定 60 秒就逾時
- mirror：中斷的 fetch 與刪除不再留下佔用空間的檔案；workspace 有讀不到的目錄或仍有 repo 借用時不刪除，不再讓 repo 損壞
- WebUI 的 GitLab 清單在範圍外的項目占滿一頁時往下讀，不再漏列「提到我」「待我 Review」等項目；追蹤的項目看過後不再重新標示，一個專案讀不到時其他專案照常更新
- WebUI 的 GitLab 編輯與討論：別人只是留言不再擋住儲存，描述過長時仍可改標題，中文標題可切換 Draft，移除不可見字元前先提示；已解決的討論可再收合，審查回覆與 draft note 讀取失敗可重試

#### CLI 與 daemon
- `uran start --rebuild` 後，default 以外的環境也改用新的 agent image；一個常駐的環境啟動失敗時照常啟動其他環境與 daemon；停用 GitLab 後移除還在執行的 oberon 與 egress-oberon
- 只套用網路或套件的變更後，其他還沒套用的設定不再被當成已套用；重建服務或熱載網路白名單中斷後把設定改回原值，下次仍會重建；多個 uran 操作不再同時重建同一個容器
- `uran status` 檢查每個執行中環境的唯讀掛載，不再只看 default；提示的 `--modes` 保留 Agent 現有的模式
- 多個 uran 指令與 WebUI 同時存設定時不再互相蓋掉 (`uran claude`、`uran agent --edit-claude`、`uran config edit`、套件學習模式)，等待後以最新的設定執行；輸入 registry 憑證時不再擋住其他操作
- 容器引擎沒有回應時，不再讓 WebUI 存檔與新的對話一直等待；`uran forward` 與 WebUI 在檔案描述符用完時不再占滿一個 CPU
- 閒置的環境停止前重新確認，不再中斷剛開始的對話、任務回合、`uran agent` 或 `uran forward`
- 環境改名後，它的轉送不再連到舊名稱的容器；改名或刪除中途失敗時還原 CLAUDE.md 與 settings.json；不能改名或刪除時列出要執行的指令
- 把 `uran agent` 的輸出導到檔案或 pipe 時不再混入 stderr 與 CRLF；`uran agent <新名稱>` 帶不合格的值時不再留下新建立的 Agent；macOS 終端機貼上超過 1024 bytes 的秘密時不再卡住
- agent home 的 `~/.gitconfig`、`~/.cache`、`~/.nuget`、`~/.claude.json`、自訂的 ignore 檔壞掉、被換成 FIFO 等特殊檔案或有殘留的 lock，或多個環境同時啟動時，agent 容器與其中的 git 不再起不來或卡住
- `uran-bg`：不同環境的同名工作不再互相覆蓋，`stop` 結束整個 process group，不再誤停 pid 相同的別的程式；升級前的紀錄不再列出
- `tasks.db` 升級前的備份中途被中斷時，下次重新備份才升級；錯誤訊息不再要你執行已移除的 `uran auto stop`

#### Claude 設定與權限
- Bash 規則不再誤擋或多問：註解、單引號與加引號 heredoc 內的文字、算術、跳脫的反引號、commit 訊息，以及 `command -v bash`、`bash --version`；`ls src/host` 等參數的路徑以 `ssh`、`nc`、`host` 結尾，`-f` 結尾的分支名，含 `PARSE` 的文字，`"$VIRTUAL_ENV/bin/pytest"`，`dotnet tool run` 之後工具自己的 `--source`
- 「讓 Agent 修改 Claude 設定」：環境刻意設定、和全域相同的值不再消失，期間改過的全域設定不再寫回舊值；一個環境失敗時不影響其他環境，也不遺失提案；`uran env claude <名稱> review` 保留換行
- 儲存 Claude 設定時，同時開啟設定頁或啟動 session 不再使儲存失敗或遺失設定；`uran agent --edit-claude` 沒有套用成功時保留修改後的複本
- `uran claude add`、`--edit-claude` 帶入的 `#!` 腳本可直接執行；拒絕和既有項目只差大小寫的名稱；SKILL.md 的 frontmatter 用不縮排的清單時不再誤標為含 hooks
- `uran claude add`：skill 之前的上層資料夾不再算進層數上限；GitLab 的檔名可以有中文與空白，太深時不再誤報成檔名不支援
- 加入 GitLab 的 skill、plugin 改用 git 取得，不再逐檔呼叫 API：檔案很多時不再逾時或被限流；有 Git LFS 的檔案時預覽會提示只有 pointer
- 加入 GitLab 的 skill、plugin 遇到限流或另一個取得進行中時，會等待與重試；marketplace 的紀錄讀不了時不再清掉既有的紀錄
- 給 agent 的規則改正：GitLab 的 repo 用 `uran/` 前綴的分支、`git fetch` 會先從 GitLab 更新，並說明 install script 已停用；auto mode 分類器的環境說明與新安裝的 `~/.uran/claude/CLAUDE.md` 一併更正
- agent 的 tool 參數錯誤時指出欄位與規則；權限模式「通知」的指令與路徑不再被換成空白；`uran-map` 列出 `.slnx` 與 `.vbproj`
- `uran-sinks`：repo 內的 ignore 檔與註解、非 UTF-8 的檔案、特殊的檔名與 C#、Python 的常見寫法不再漏列；`--diff` 改和分歧點比，太大而沒掃描的檔案會列出
- WebUI 的「變更」與 checklist：未追蹤的檔案很多時不再逾時，還沒有 commit 的 repo 也能使用；repo 狀態不再因 split index 或 `.DS_Store` 誤報有未提交的變更

#### 套件與網路
- 只改環境的網域、閒置時間等設定時不再重建 portia 而中斷下載；一個慢的 registry 或一個環境的大量、停住的下載，不再卡住其他環境的安裝
- portia 的稽核寫不進去時仍全部拒絕，磁碟空間恢復後自動恢復服務，不再持續回 503
- npm 套件名稱可含大寫 (例如 `JSONStream`)，能加入白名單、由 agent 申請與在學習模式審查；大小寫要完全相同，不會放行 `jsonstream`
- 私有 npm registry 的 tarball 檔名帶 scope (例如 GitLab) 或標成 `Content-Encoding: gzip` 時，下載不再失敗；私有 NuGet registry 連不上時不再排隊各等一次逾時
- `uran package upstream add`、`remove` 中途失敗時，不再留下沒有人用的憑證，或漏掉稽核與 portia 的更新
- 套件學習模式不再列出環境自己已允許的套件，避免確認後放寬到所有環境；CLI 等待確認時不再清掉 WebUI 重新開始的學習，WebUI 審查時提示紀錄截斷與略過的名稱
- 停用誘餌期間的連線，重新啟用後不再鎖住環境

#### 衛星與稽核
- `uran audit` 與套件學習模式不再把失敗的下載算成已下載，改列在「套件下載 (失敗)」；稽核頁顯示失敗原因與環境
- `uran audit` 讀取期間稽核檔輪替或刪除時，不再漏掉最新的紀錄或整份失敗；報表不再列出一律為 0 的 worker
- 主機稽核：daemon 與 CLI 同時寫入時，兩筆不再接在同一行；`push`、`create_mr`、`mr_update` 等記實際操作的專案；被拒絕的操作不再留下已執行的紀錄
- 用量回報：一回合用了多個 model 時 token 各記到自己的 model，不再重複計，tool 內容超過 1 MiB 時用量與稽核都不再漏記；agent 查詢用量時不再擋住其他 agent，配額沒有改變時不再重複送出
- miranda、oberon 接受 core 的連線失敗一次後，不再永久停止接受；有等待中的核准時，`uran down` 不再等到強制終止
- 用量分析頁：Safari 等瀏覽器按「匯出 JSON」沒有下載檔案
- 用量統計：WebUI 對話與任務 (`claude -p`) 主對話的 token 沒有記錄；resume 的 subagent 重複計算

## [0.5.0] - 2026-12-22

### 升級注意
- GitLab 的觸發者與信任的使用者拆開，升級後觸發者是空的：在設定好之前，GitLab 上 `@bot`、觸發 label、指派都不會建立任務。用 `uran config set gitlab.trigger_users <你> --yes` 或 WebUI 的「設定 → 任務佇列」設定
- 任務佇列升級後是關的：要接 GitLab 任務的 Agent 需在 `modes` 加上 `tasks` (`uran agent <名稱> --modes …,tasks`，或 WebUI 的「設定 → 工作模式」)；沒開之前 oberon 不輪詢 GitLab
- Supervisor 和 Agent 的待辦已移除：`supervises` 由遷移自動刪除，`tasks.db` 裡的建議和待辦也會刪除
- `settings.toml` 與 `tasks.db` 都有遷移，不支援降回 0.4.0

### Added
- 可用 Homebrew 安裝 (`brew tap puckwang/uran https://github.com/puckwang/uran`、`brew install uran`)；release workflow 釋出後自動更新 `Formula/uran.rb`
- WebUI 對話中 Agent 的選擇題可選「其他」自行輸入回答
- WebUI 對話中 Agent 回覆的 GitLab 參照 (`group/project!12`、`group/project#3`，以及依對話中最近提到的專案的 `!12`、`#3`) 自動成為連結
- WebUI 左側對話清單標出回合結束後還沒看過的對話 (標題加粗、綠點)；對話底部顯示「回合結束」
- MCP tool `comment_on` 可留在 MR 的程式碼行上 (`file`、`line`、`side`、`sha`)：WebUI 的對話與 Thread 也能在程式碼行留言
- `gitlab.push_key_shapes`：push 含 key 形狀 (`glpat-`、`PRIVATE KEY` 等) 時可改為只通知 (照常推送，WebUI 通知與稽核)；預設照舊擋下，已設定的秘密一律擋下
- `gitlab.comment_filters`：留言清洗的跨專案引用跳脫、GitLab 網址去連結化、mention 範圍、圖片與 HTML 可分項設定 (預設照舊)；quick action 與秘密一律處理
- WebUI 的 markdown 程式碼區塊 (對話、GitLab 的描述與留言、回覆預覽) 可一鍵複製
- WebUI 頂列顯示等待、處理中、待核准、完成、失敗 (取代原本的核准按鈕；總覽頂端列不再重複)
- WebUI 主對話與 Thread 面板中，Thread 的計畫以勾選清單顯示
- MCP 的 tool 清單依工作模式：沒開指揮的 Agent 不列 `spawn_thread`、`message_thread`、`read_thread`、`list_threads`、`close_thread`、`approve_request` (省 context)
- 一個 Agent 都沒有時，`uran start` 與 WebUI 自動建立 `default` Agent (對話＋指揮)，可改名、刪除
- Agent 的工作模式 (`agents.<名稱>.modes`：對話一律開，另可開 `coordinate` 指揮、`tasks` 任務佇列)、Thread 層數 (`thread_depth`，1–3) 與 `effort` (`CLAUDE_CODE_EFFORT_LEVEL`)；CLI 為 `uran agent <名稱> --modes`、`--thread-depth`、`--effort`，WebUI 的 Agent API 一併提供
- 每段 Thread 都有一個任務：`spawn_thread` 新增 `target` (`group/proj!12` 為 MR、`group/proj#3` 為 Issue，照「由 MR 或 Issue 建立任務」的規則檢查；省略為自訂任務)，任務由那段 Thread claim、回傳 `task_id`；Thread 內的 GitLab 任務 tool 用它，不帶任務的 `clone`、`push` 不另建 repo 任務；任務只有那段 Thread 能用。Thread 封存時任務依最後狀態結束 (待審查、閒置為完成，失敗為失敗)，任務被取消時停止 Thread 的回合
- `spawn_thread` 新增 `model`、`effort`：存在 Thread 上，之後的每個回合都沿用 (省略時用 Thread Agent 的設定)
- Thread 可以再開 Thread：層數依最上層主對話 Agent 的 `thread_depth`，喚醒通知送給上一層；整棵樹同時進行中最多 8 段；代你核准只有最上層的主對話能用；封存上層時回合已結束的下層 Thread 一併封存
- WebUI 任務頁與任務面板可重新開啟 `done`、`failed`、`cancelled` 的任務 (`POST /api/tasks/{id}/reopen`)：Thread 的任務取消封存那段 Thread、回到由它處理，其他任務回到佇列；在對話頁取消封存 Thread 時，它已結束的任務一併重新開啟；主對話的 Thread 卡片顯示「任務 #N · Agent · model · effort」

### Changed
- **不相容**：只有開了任務佇列 (`modes` 含 `tasks`) 的 Agent 能接未指派的任務 (`list_tasks`、`claim_task`)，也只有它們能被指派或轉移任務 (`uran task add --agent`、WebUI 的指派、批次分派、立即開始、`transfer_task` 與 WebUI 的轉移)；沒有任何 Agent 開任務佇列時，oberon 不輪詢 GitLab 的 To-Do 與觸發 label (To-Do 不再被標為 done)
- **不相容**：Thread 的指揮改由工作模式開關：Agent 開了指揮 (`modes` 含 `coordinate`) 才能開 Thread，自己一律可以，`coordinates` 為可指揮的其他 Agent (`["*"]` 為全部)；遷移 `2026122120_work_modes` 讓 `coordinates` 有值的 Agent 開指揮，其他 Agent 只有對話
- **不相容**：拆開 GitLab 的觸發者 (`gitlab.trigger_users`，以及 `gitlab.mr.trigger_users`、`gitlab.issue.trigger_users`) 與信任的使用者 (`trusted_users`)；升級後需重新設定觸發者 (`uran config set gitlab.trigger_users <你> --yes` 或 WebUI 設定 → 任務佇列)
    - 觸發者：`@bot`、觸發 label、指定 reviewer、指派會建任務，`@bot` 的留言是對 agent 說的話；預設沒有人
    - 信任的使用者：只讓內容可信 (建立者、背景討論)，`@bot` 的留言也只當參考，不能觸發
    - Claude 訂閱的觸發者限制只算觸發者
- WebUI 的 Agent 頁改以左側選單切換區塊 (模式、執行、Context、Tool、CLAUDE.md 與 Tool 權限、用量、對話、Repository、程序)，網址帶區塊 (`?section=`)；「模式」以對話、指揮、任務佇列三張卡片設定 (指揮的其他 Agent 為不行、勾選的或全部，最多幾層、代你核准；任務佇列的同時執行數)，放寬時先確認；「執行」新增 Effort
- WebUI 的設定全部以左側選單切換：GitLab 拆成 GitLab (連線、範圍、信任的使用者)、MR、Issue、Push 與留言三個項目，不再有頁內的區段導覽；新增「工作模式」(三種模式的說明與 Agent × 模式的表，勾選直接儲存) 與「任務佇列」(開著的 Agent，以及從 GitLab 建任務的觸發、觸發者、不受信任的建立者、輪詢間隔、接手權限；設定鍵不變)
- WebUI 任務頁成為工作項目的總覽：頂端的說明與流程列 (來源 → 佇列中 → 處理中 → 今天完成／失敗 → 執行中的 Agent)，清單多了類型、來源、對話欄，Thread 的任務縮排在父任務下；clone、push 自動建的 repo 任務不再列出
- WebUI 新增對話時，Agent 選單旁標出 Agent 開著的工作模式 (指揮、任務佇列)
- WebUI 待核准更明顯：對話的 Agent 有待核准時列在輸入框上方；頂列核准按鈕有待核准時變色並脈動；分頁標題的數字含等你回答的權限詢問
- WebUI 對話狀態更好分辨：執行中藍色外框轉圈、等你回答琥珀色並標「等你」排在最上面、完成綠、失敗紅
- WebUI 對話的輸入框下方改顯示模型 (最近一個回合實際使用的)，不再顯示 permission mode
- push 被秘密掃描擋下時，錯誤列出每處的位置 (最終差異或 commit、檔案:行，或 commit 訊息與作者) 與類別 (已設定的秘密或 key 形狀)，最多 20 處；不說是哪一個秘密。管理者在 WebUI 核准頁的通知與稽核 (`push_secret`) 看得到秘密的名稱，總覽的安全事件也會列出
- 自動壓縮預設在 context 接近 400k 時壓縮 (`agents.<名稱>.compact_tokens` 預設 `400000`，同 Claude Code 對 1M 模型的建議值)，並一律明確帶給 Claude Code，避免 resume 超過 400k 的對話時放大到 1M 才壓縮
- `agents.<名稱>.compact` 只能設 `0` (關閉)，移除百分比 (1M 模型上百分比會把容量放大到 1M)；`compact_tokens` 最小改為 `100000` (Claude Code 的下限)。既有設定自動遷移：百分比刪除改用預設，低於 100000 的容量改為 100000
- `tune_self` 不再能調 `compact`，`compact_tokens` 範圍改為 `100000..=400000`

### Fixed
- `uran claude add <資料夾>`：略過 `.git`、`.hg`、`.svn`，git repo 內的 skill 不再因 `.git/index` 非 UTF-8 而失敗
- `uran claude add gitlab:`：資料夾的檔案與子資料夾合計超過 499 個時錯誤「too many entries (max 499)」；改為最多讀 3000 個項目 (檔案上限仍為 1024)
- WebUI「指派給 Agent」勾「建立後立即開始」時錯誤「task N is not waiting in the queue」：任務建立後要先向 GitLab 確認，改為排入分派佇列，確認後自動開始；保留中的任務按「立即開始」時說明在等什麼
- WebUI 左側對話清單的「⋯」選單被下一列的文字蓋住；下方放不下時改為往上展開
- WebUI 每次開對話都從頭讀取並顯示載入中：最近開過的 8 段對話留在記憶體，再開時立即顯示，只讀新的事件

### Removed
- **不相容**：移除 Supervisor (`agents.<名稱>.supervises`、`uran agent --supervise`、MCP tool `supervise_status` 與 `guide`、建議的 hook、WebUI 的監督設定與總覽的 Supervisor widget)；`settings.toml` 以遷移 `2026122110_remove_supervises` 自動移除 `supervises`，`tasks.db` 的建議一併刪除
- **不相容**：移除 Agent 的待辦 (todo)，改用 Claude Code 內建的 Task 工具 (TaskCreate、TaskUpdate)：拿掉 MCP tool `todo`、`uran todo`、WebUI 的待辦分頁與 Agent 頁的待辦區段、卡片的待辦數 (`GET /api/agents/todos`)；`tasks.db` 的待辦一併刪除

## [0.4.0] - 2026-12-21

### Security
- GitLab 留言清洗：修正在 `&#64;all` 等 HTML entity 前加反斜線、或以 NBSP 等 Unicode 空白行切分段落，可繞過 mention 白名單產生 `@all` 的問題；另移除 soft hyphen、tag 字元、variation selector 串等看不見的字元，並跳脫加引號或不以英數開頭的跨專案 label、milestone 引用 (`proj~"a b"`、`proj~-x`)

### Added
- WebUI「用量分析」頁 (使用者選單)：依期間、Agent、模型篩選，可勾選 session 只看它們；總覽 (token、Cache hit、金額)、趨勢 (加 Cache hit 線)、token 的組成、依模型、依 session、依 tool；Session 詳細由 transcript 讀出每次 API 呼叫的 context 與 output，標出壓縮、subagent 啟動與超過 1 萬字元的 tool 結果，並自動診斷 (context 暴增、沒有壓縮、subagent 用 Opus、大的 tool 結果、cache 重寫)；可匯出 JSON (只有 metadata)
- Agent 的省用量設定 (WebUI「Agent 設定」與 `settings.toml`)：`subagent_model` (subagent 的模型)、`compact_tokens` (以 token 數設定自動壓縮的 context 容量，例：150k)、`context_1m = false` (關閉 1M context)、`read_gate` (Read 不帶 `limit` 讀超過這個大小的檔案時擋下，請 Agent 分段讀；預設 40000 bytes)；自動壓縮的百分比可選到 10%
- MCP tool `usage_report` (自己的用量與診斷)、`tune_self` (調整自己的低風險設定，每天 10 次，寫稽核)、`draft_issue` (起草 uran 的 GitHub Issue，回預填網址由你送出)
- 權限模式 (`[permissions]`、`uran permission`)：要核准的動作 (`package`、`forward`、`transfer`) 與 managed-settings 的規則可各自設為詢問、通知 (直接執行，WebUI 核准頁顯示通知)、不通知或禁用；放寬需 `--yes`
- 主對話代核准：Thread 請求的核准在 `agents.<名稱>.approves` 內時喚醒主對話，主對話以 `approve_request` 決定；核准只限 Opus、每回合 5 筆，30 秒後才生效，期間 WebUI 可取消
- WebUI 對話中編輯 `CLAUDE.md`、`.claude/` 的權限詢問可選允許 1 小時、這段對話都允許或永久允許 (改為通知)
- 核准後重試只帶 `approval_id`：core 記下建立核准時的參數，不必重送留言或描述全文
- WebUI 核准頁顯示通知；已處理的核准記下核准者 (你、權限模式、主對話)
- Bash 的 deny、ask 規則拆開指令再比對：`sh -c`、`env`、`timeout`、`xargs`、`eval`、路徑、引號、`$(...)` 等寫法不再繞過 (例如 `sh -c 'uran-bg start'`)；看不出要執行什麼時改為詢問
- WebUI 對話可改名 (對話頁的「⋯ → 改名」、左側對話清單每列的「⋯」，`POST /api/chats/rename`)；新增 MCP tool `set_title`，新對話由 Agent 自動命名一次，你改過的標題不再被覆蓋
- WebUI 對話可複製訊息 (滑過時出現)；Agent 回覆中的 https 網址 (例如 GitLab 的 MR) 自動成為連結
- WebUI 權限詢問依 tool 分段顯示 `Write`、`Edit`、`MultiEdit` 的檔案與內容、`Bash` 的指令 (以原本的換行顯示)
- WebUI Agent 頁的模型選「預設」時，標出近 7 天實際用到的模型
- WebUI 沒有分頁的表格底部顯示總筆數；分頁只有一頁時改顯示總筆數
- agent 容器的 git 不列 lock 檔與 minify、source map 檔的 diff (`~/.gitattributes_global`；`git diff --text -- <檔案>` 仍可看)
- agent image 新增 `uran-map`：只讀 git tree 列出 repo 概況 (語言、manifest、目錄、測試目錄、最大的檔案)，當作 agent 專案地圖的骨架；agent 規則改為先讀專案地圖、LSP、Grep 定位，再分段讀檔
- 網路白名單可暫停、恢復網域而不移除 (`uran network pause|resume`，WebUI「設定 → 網路白名單」的狀態欄)
- 沒有 repo 使用、超過 `gitlab.mirror_retention_days` 天 (預設 30) 沒有 fetch 的 mirror 由 daemon 自動刪除
- WebUI 對話中 Agent 的選擇題 (AskUserQuestion) 顯示成可點的選項，點選即送出回答
- 每個 Agent 可關掉 Claude Code 內建 tool (`agents.<名稱>.disabled_tools`，WebUI Agent 頁勾選)，tool 從 context 拿掉以省 token
- WebUI 對話與 Thread 的「⋯」可在新視窗開啟；安裝成 App 時每次啟動都開新視窗

### Changed
- **managed-settings 的 deny 規則依風險分類**：讀秘密、改 credential 與 remote、外送類維持禁用；在主機上會執行的 workspace 檔案 (`.git/hooks`、`.vscode`、`.envrc`、`.husky`、`.pre-commit-config.yaml`、`.mcp.json`) 也維持禁用；其他 (例如 `tmux kill`、改 `.gitlab-ci.yml`、`~/.claude/CLAUDE.md`) 預設改為通知；`uran-bg start` 預設改為通知
- WebUI 導覽：「新增對話」從頂列的「＋」移到左側導覽 (全部對話上方)；使用者選單改為稽核紀錄、系統、設定 | 登出，核准通知移到「設定 → 一般」
- WebUI 設定：「管理 Agent」「管理環境」移到私有 registry 之後，進去後左側選單仍在；畫面上的「Environment」一律改稱「環境」
- WebUI 頂列的兩個配額圓餅圖各自成為一顆按鈕，與旁邊的圖示對齊，各自有提示；移除「僅供參考」
- WebUI 核准的風險與說明文字精簡
- WebUI「設定 → GitLab」與 Secret 的 GitLab「建立 token」連結改為預設 fine-grained token (只帶入名稱，要勾的權限在提示裡)
- WebUI 執行中的對話，頭像外框有呼吸動畫
- WebUI Agent 只回表情或短回覆以常用的反應表情結尾 (例如 `已改好 👍`) 時，表情標在你的訊息上
- WebUI「GitLab」卡片檢視改為無限捲動
- agent 共用規則 (managed CLAUDE.md) 精簡約 4 成 (10.9k → 6.2k 字元)，新增「回覆精簡」規則；Thread 的計畫改為 3 步以上才列，用 TaskCreate／TaskUpdate 而不是每步重寫 TodoWrite；`FINDINGS.md` 只寫真問題，誤報只寫類別與筆數
- WebUI 同一個瀏覽器的所有分頁與視窗共用一條即時更新連線 (原本每個分頁一條，開多個視窗會用光瀏覽器對同一個站台的 6 條連線)
- clone 的 repo 可只保留 `.claude/rules/` (`gitlab.repo_claude.keep` 新增 `claude_rules`，預設保留)

### Fixed
- WebUI 的金額約為實際的 15 倍：`claude -p` 以 `--resume` 繼續時 `result` 的 `costUSD` 是同一 session 的累計值，之前逐回合加總。改為每回合的 token × 模型單價 (cache write 依 5 分鐘與 1 小時 TTL 分開計價；hook 多回報 1 小時的 cache write)，互動 session 也有金額
- 總覽的 Agent 執行時間只算 Auto，對話的回合顯示 0 秒：改為合併 Auto 與對話回合的時間 (重疊只算一次)
- WebUI Agent 頁底部出現水平捲軸 (收起的說明提示仍佔版面)
- WebUI clone 建立的 repo 任務在 session 結束後被標成卡住

## [0.3.0] - 2026-12-16

### Added
- WebUI 新導覽：左側只留總覽、全部對話、任務、GitLab，下方為無限捲動的對話清單 (分未封存與已封存，已封存預設收起；篩選收在漏斗按鈕的選單：顯示 Thread、Agent；狀態以 Agent 頭像外框顏色表示)；新增對話為頂列的「＋」；「全部對話」頁放大顯示清單 (搜尋、依 Agent 篩選，同樣分封存群組)；設定、系統、稽核紀錄移到右上的使用者選單，核准移到頂列 (待核准數)；Agent、Environment 收進「設定 → 管理 Agent／管理 Environment」
- WebUI 頂列右側以兩個圓餅圖顯示訂閱配額 (5 小時與每週，中間為百分比，顏色的門檻同總覽；hover 顯示重置時刻)
- Agent 頭像可選圖示 (`agents.<名稱>.icon`，16 個圖示)，與同時執行的任務數 (`agents.<名稱>.parallel`，1–8，預設 1)
- WebUI「GitLab」頁可切換卡片檢視 (同處理序列)，並可勾選多個 MR、Issue 批次分派給 Agent (`POST /api/tasks/dispatch`，最多 50 個)：立即開始時排隊，daemon 依 Agent 的同時執行數依序開始；不受信任的項目不自動開始
- WebUI 對話顯示 Agent 的計畫進度：以 Task 工具 (`TodoWrite`、`TaskCreate`、`TaskUpdate`) 列出的步驟顯示在對話頂端 (完成數、進行中的項目，可展開)，Thread 卡片與對話清單以頭像外框的進度環表示；Thread 的提示詞要求先列計畫再實作
- WebUI 對話頁：tool 呼叫預設隱藏，只顯示執行中的一個 (「⋯ → 顯示所有 tool 呼叫」)；「執行中」在所有訊息的最下面、與訊息同一欄；正常的回合結束不顯示；移除「變更」分頁；內容寬度可選窄、標準、寬、全寬；點 Thread 以左右分割在右側開啟 (寬度可拖曳)
- MCP tool `spawn_thread` 可帶 `title` (1–60 字元)：Thread 在清單與面板上的短標題
- WebUI 的 Secret 與「設定 → GitLab」有「建立 token」連結：GitHub 帶入 fine-grained PAT 的名稱與 Contents 讀寫；GitLab 依 `gitlab.url` 帶入名稱與 `api` scope (只限 https 網址)
- WebUI 對話的回合進行中仍可輸入：送出的訊息排入 (最多 5 則，可取消)，回合結束後合併成下一個回合自動送出 (`POST /api/chats/unqueue`)
- agent 可直接 push：`push` 不必帶任務 (用 claim 中的同專案任務或建立 repo 任務)，容器內的 `git push` 經 `git-remote-uran` 轉成 `push`；新分支與 uran 建立的分支直接推，別人的既有分支依新設定 `gitlab.push_foreign` (預設詢問，只限 fast-forward)，預設分支一律拒絕
- `clone`、`checkout` 一併取得同一個 GitLab、範圍內的 submodule (深度 2、最多 20 個)，範圍外的列在 `skipped_submodules`
- WebUI「設定 → 維護」可刪除沒有 repo 使用的 GitLab mirror (`POST /api/mirrors/delete`)
- 新增 WebUI「設定 → 權限」：GitLab 操作 (clone、push、開 MR、留言、Issue 更新、接手任務、reviewer、approve、push CI) 各自選允許、詢問、拒絕；詢問的操作由你核准後 agent 帶 `approval_id` 重試 (新增 `gitlab.allow.claim`、`gitlab.approval.{clone,push,create_mr,comment,issue_update,mr_update,claim}`)
- 新增 WebUI「GitLab」頁：以 bot 身分讀寫範圍內的 MR、Issue 與留言 (留言、討論串、label、reviewer、assignee、milestone、標題描述、Draft、approve、merge、重新執行 pipeline、關閉與重新開啟、Issue 的到期日與機密、由 Issue 建立 MR)，描述與留言以 markdown 顯示 (圖片與附件連回 GitLab)，可直接指派給 Agent；merge 只開放給 WebUI，綁定確認時的 HEAD
- 總覽新增「我的 GitLab」(待我 Review、我的 MR、指派給我、提到我) 與「追蹤」widget，點開在側邊欄看完整內容；追蹤的項目由 daemon 每 2 分鐘查新動態
- 新增 MCP tool `wait_approval`：等一個核准有結果，最多 10 分鐘
- 新增 WebUI 對話的 Thread：Agent 設定 `coordinates` (`uran agent <名稱> --coordinate`、Agent 頁「指揮」) 列出的 Agent 可由它的對話以 MCP tool `spawn_thread`、`message_thread`、`read_thread`、`list_threads`、`close_thread` 指揮，Thread 以 `report` 回報；Thread 回合結束時主對話自動被喚醒 (每小時最多 12 次)；新狀態「待審查」；對話頁的 Thread 縮排在主對話底下，右側 Thread 面板依狀態分組 (可收起，有 Thread 等你處理時以點提示)，主對話中有開出的 Thread 連結，開過多段 Thread 的主對話頭像不同；`uran chat list` 多 `PARENT` 欄
- WebUI 的「結束對話」改為「封存」，已封存的對話可以取消封存再接續 (`POST /api/chats/reopen`；Agent 被刪除或改名過的不行)
- 新增 WebUI「對話」：對 Agent 下指令、即時看輸出、接續下一句、回答權限詢問 (10 分鐘沒回答視為拒絕；任務回合與不受信任的任務不詢問)、每個回合的時限 `web.chat_minutes` (預設 300 分鐘，等回答權限詢問的時間不計入)、看 repo 的 diff；新對話與 Claude 網頁版相同 (直接輸入第一句、Enter 送出)，以頭像顏色區分 Agent；任務面板可「立即開始」(任務回合，也是可接續的對話)；`uran chat list|show|stop`
- WebUI 新增私有套件 registry 的管理、刪除 agent 登記的 repo (Agent 頁)、在待處理套用等待確認的設定遷移
- 新增 GitHub Release 的第三方授權聲明 `THIRD-PARTY-LICENSES`：列出 uran binary 靜態連結的 Rust crate 與其授權全文，放在 `uran-macos-arm64.tar.gz` 內，也單獨上傳
- 新增 Agent 的 permission mode `[agents.<名稱>] permission_mode` (`default`、`acceptEdits`、`plan`、`auto`、`dontAsk`)，session 與任務回合都適用；`uran agent <名稱> --permission-mode`，WebUI 的 Agent 頁可改
- 新增 GitLab 留言的前綴與後綴 `gitlab.comment_prefix`、`gitlab.comment_suffix` (`{agent}` 換成 Agent 名稱)，加在 agent 的留言與回覆、送出審查的總結與 MR 描述；WebUI「設定 → GitLab」可改
- 新增 WebUI 檔案編輯區 (CLAUDE.md、settings.json、Tool 權限、Status line) 的 Toolbar：「格式整理」(Markdown、JSON) 與「放大」(全畫面編輯，右上角縮小)
- 新增 WebUI「設定 → 資料庫」的轉送到主機 (暫時或永久，預設關閉)；永久的存在 `db.forward`，停用 db 時一併移除
- WebUI 由 MR 或 Issue 建立任務時，專案欄可貼上網址，自動填入類型、專案與 iid (只接受 `gitlab.url` 之下的網址)
- 新增 Claude 訂閱 (OAuth) 的觸發者限制：GitLab 的信任的使用者 (三個名單合起來，不含 bot) 多於一人時，不建立、不接手、不開始 GitLab 任務，`--yes` 與核准都不能繞過；接手前重新確認觸發者仍在名單，不在的取消並說明原因；以 API key (`anthropic-api-key`) 執行時，多人的 GitLab 任務只在載入 key 的 Environment 容器處理 (互動 session、對話也可以)
- 新增條款風險的警告：WebUI 鈴鐺、設定 → GitLab 的信任的使用者、GitLab 頁，以及 `uran start`、`uran status`；WebUI 儲存設定與 `uran config set|unset`、`uran secret unset` 會造成停止時先警告
- 新增待處理項目「需要 uran start」：執行中的 core daemon 讀入的 GitLab、WebUI 設定或秘密與現在的不同時列出
- 新增 `gitlab.mr.comment_draft` (預設關閉)：agent 在 MR 上的留言存成 bot 的 draft note，由你在 WebUI 任務面板檢視、全部送出或逐則刪除 (都先確認、寫稽核)；Issue 不受影響
- 新增 MCP tool `propose_reply`：agent 提出 GitLab 回覆，由你在 WebUI 預覽 (markdown，不顯示 HTML 與圖片、只有 https 連結)、可編輯後核准，daemon 再以核准的內容發出；稽核記原文與發出內容的 SHA-256
- 新增 `read_threads` 的 `note_offset`，可讀過長 thread 的其餘留言；行內留言可帶 `sha`，指定審查時的 commit
- WebUI 新增斷線提示、登入嘗試太多次時的倒數、複製鈕 (任務 ID、來源連結、重建指令)，以及分頁隱藏時的核准通知；listen 的 port 顯示程序名稱
- 新增 supervisor 的 `guide` 可指定 `task_id`，只給處理那個任務的 session
- WebUI 設定頁「待確認」可看到提議的值；自備的 WebUI 憑證快到期時列入待處理
- WebUI 任務的欄位排序 (ID、狀態、Agent、建立時間)，篩選寫進網址 (`#/tasks?status=&q=`)；核准可依到期、建立時間、狀態、Agent 排序，處理後的訊息附稽核連結；對話清單可依 Agent 篩選
- WebUI 失敗或取消的任務依失敗原因列出下一步：重新排入、交給其他 Agent (重新排入後由選的 Agent 立即開始)、看 log
- WebUI 總覽的 widget 標題旁顯示上次更新，停止自動更新時變灰；設定第一次載入顯示骨架、空的任務清單附「新增任務」；資料庫未啟用時停用轉送區；網路白名單輸入 `*.` 時提示改用「含子網域」
- WebUI 無障礙：篩選列為 search 地標、總覽的列可念出操作方式、頁首念出權限詢問數、圖表的文字替代含時間範圍與合計，送出中只在按下的按鈕轉圈
- WebUI 的轉送可指定主機 port (預設同容器 port)：1024 以下的容器 port 也能暫時轉到其他主機 port；轉送的表格列出主機與容器 port
- WebUI 的 draft note 標示不是本任務建立的 (別的任務、已結束、來源不明)，可「只送出本任務的」，全部送出前列出它們；還沒送出的 draft 列在鈴鐺的待處理
- agent 容器內的 `git fetch`、`git pull` 會先由 uran 從 GitLab 更新 mirror (新 MCP tool `fetch_repo`)，agent 仍不持有 token
- 誘餌檔新增 13 個 (`terraform.tfstate`、`backup.sql`、`dump.rdb`、TLS 私鑰、`wp-config.php`、`litellm_config.yaml`、`.pypirc`、`docker-compose.yml`、`laravel.log`、`swagger.json`、`.bash_history`、`.DS_Store`、`config.bak`)；agent 連到誘餌裡的假主機時也停止並鎖住 Environment
- agent 容器的全域 .gitignore (`~/.gitignore_global`，`core.excludesFile`) 預設排除 `.DS_Store`
- Agent 可設自動壓縮 (`agents.<名稱>.compact`：關閉或開始壓縮的 context 百分比；WebUI 的 Agent 設定)
- `uran audit --section requests [--json]`：每次 API 請求的金額 (`cost_usd`) 與 input、output、cache read、cache write token、model、session (Claude Code OTel `api_request` 的原始值，供分析)
- WebUI 對話中 Agent 只回 👍 或 👀 時，不顯示為回覆，改標在使用者最後一則訊息上 (沙箱 CLAUDE.md 提示不需要回覆時這樣用)
- agent 容器的 `uran-bg`：背景執行 dev server 等長時間的程式，回合結束後繼續執行 (`start`、`list`、`logs`、`stop`)；每次啟動都要使用者確認 (managed-settings 的 ask)，要給使用者看時再以 `request_forward` 轉送
- WebUI 對話頁按頂列的核准時，核准開在右分割 (不離開對話；再按一次關閉)
- WebUI 顯示金額與四種 token：總覽的 Agent 活動、看板的任務用量、Agent 頁的 token 表多了金額 (`claude -p` 回合的 `result`，記在用量 `kind = cost`)，提示列出輸入、輸出、快取讀取、快取寫入
- WebUI 可安裝成桌面 App (PWA 的 manifest 與圖示，`display: standalone`；沒有 service worker、不能離線)

### Changed
- WebUI 主對話的 Thread 通知改為頭像、Thread 標題與狀態，不顯示 Thread 的 id 與給 Agent 的原文；Thread 面板只分處理中與已封存，卡片標題最多兩行、「⋯」可封存，「Thread」按鈕移到標題列右側
- 主對話的提示詞與 `spawn_thread` 說明改為盡量把工作拆給 Thread
- **不相容**：GitLab 操作的預設放寬：clone、push、開 MR、任務內留言、Issue 更新、接手未指派的任務預設允許；`approve`、`mr_update` 的開關預設開啟 (仍預設詢問)；從舊版升級時較嚴的舊值保留
- `uran logs auto` 改為 `uran logs tasks` (任務回合的開始與結束)；WebUI 稽核的「Auto log」改為「任務執行」
- 需要核准的 MCP tool 呼叫改為等你決定 (最多 10 分鐘)，核准後由 miranda 自動帶 `approval_id` 重試，不必再通知 Agent (`push`、`request_related_mrs` 為了不超過 tool 的逾時，核准後交回 Agent 重試)；WebUI 對話的回合已結束時，核准或拒絕後自動接續下一句 (你按停止的回合不接續；接續失敗時對話顯示原因)
- 總覽的完成序列與頂端的已完成、已失敗改以任務結束為準，含在 `uran agent` 或對話中完成的任務，並標示來源；已失敗只算 `failed`，取消、重新排入改為灰色
- MCP 合併單一功能的 tool (44 → 35 個)：`todo_*` 改為 `todo {action}`、`checklist_*` 改為 `checklist {action}`、`list_projects`、`list_mrs`、`list_issues`、`list_branches`、`list_pipelines` 改為 `gitlab_list {kind}`；舊名稱不再可用，core 的核准、稽核與權限不變。自訂的 Claude Code 權限規則若寫了舊的 tool 名稱 (如 `mcp__uran__list_mrs`)，需改為 `mcp__uran__todo`、`mcp__uran__checklist`、`mcp__uran__gitlab_list`，否則不再生效
- `read_threads`、`read_issue`、`mr_versions` 的差異、`read_reports`、`search_code`、`checklist` 的 `list` 改為分頁 (一次約 24 KiB，以 `offset` 與 `next_offset` 接續)：原本最多回傳約 512 KiB，超過 Claude Code 能讀的大小
- 精簡 agent 的規則 (`/etc/claude-code/CLAUDE.md`) 的 Task List 段落：各 tool 的用法改由 MCP tool 的說明提供，只保留安全規則，減少每個 session 開場的 context
- agent 讀檔、搜尋改用 Claude Code 的 Read、Grep、Glob (agent 規則)
- WebUI 存設定後，所有 `gitlab.*` 與 Secret 都提示需要 `uran start` 才生效；CLI 設 `gitlab-bot-token` 時也提示
- WebUI 的待處理從總覽的 widget 移到頂列的鈴鐺 (數量；有嚴重的為紅)，略過的項目可在清單下方還原
- WebUI Agent 頁的模型改為選單 (預設、opus、sonnet、haiku、其他)，與其他欄位一致
- WebUI 表格內的說明 icon 與標題旁的 ⓘ 一致
- WebUI 處理序列的計時條改為原生 progress (螢幕閱讀器讀得到)、卡片標題為 heading；縮小版滑過或 focus 時展開完整標題
- WebUI 處理序列與完成序列的卡片重新排列：狀態一律在卡片頭右側 (完成序列含多久以前)、來源與時間併成一列、用量貼齊卡片底、執行中改稱「處理中」(與狀態列一致)；失敗的執行不再加紅框
- `docs/cli.md` 的 Remote Control 改為只限帳號擁有者本人，不要共用 Claude 帳號
- managed 設定一律禁用 `bypassPermissions` (`disableBypassPermissionsMode`)，含 `--edit-claude --no-ask`
- WebUI draft note 的「全部送出」只送出清單上看過的 (逐則送出，最多 20 則)，檢視後才新增的不送；超過 20 則時停用，先刪除或在 GitLab 上分批送出；中途失敗時顯示「已送出 n／N」與原因，提示重新載入，任務事件記 `drafts published n of N`
- `gitlab.mr.comment_draft` 開啟時，`review reviewed` 只送出自己那一則 (不設 Reviewed 狀態)，agent 同時新增的 draft 留給你
- 核准的回覆 (`propose_reply`) 逾時、GitLab 可能已套用或被拒絕時不再重試 (改為 denied 並記下原因)，避免重複貼出；確定沒送到 GitLab 時 (oberon 未連線或未初始化、限流、連不上 GitLab) 稍後重試
- `uran agent --edit-claude` 與 WebUI 的 Claude 設定：宣告了 hook 或 MCP server 的 plugin、skill 資料夾 (`commands/`、`agents/` 等為整個目錄) 內任何檔案的變更、hook 與 `settings.json` 引用的路徑 (`~/.claude/…`、`${CLAUDE_PLUGIN_ROOT}/…`)、`.md` 以外的任何檔案，都要輸入 `yes`
- **不相容**：`agent.memory` 需要單位 (k、m、g) 且至少 512m；`gitlab.comment_prefix`、`comment_suffix` 不可有 `@mention`、`&`、圖片，HTML 只限 sub、sup、b、i、em、strong、small、br。不符合時所有指令拒絕執行，需手動修改設定
- 依設定或名單略過的 To-Do (動作、觸發者、範圍等) 標為 done，不在 bot 的清單累積；之後改設定也不會再處理，需重新 @ bot
- 已核准的不受信任任務在排隊超過一天時不再過期 (仍綁定任務內容與 MR 的 HEAD)
- WebUI 的手機版 (390px)：導覽改為抽屜、篩選收成按鈕、稽核紀錄改為卡片並依日期分組、設定與稽核的分頁改為下拉、按鈕至少 44px、對話的清單與內容分開顯示
- WebUI 以中文顯示稽核的主機事件、uran 的 Tool、任務回合的停止原因、core 的常見錯誤，原文放在 title 或「詳細」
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
- WebUI 對話與任務的回合不提供 AskUserQuestion (`claude -p` 只會變成權限詢問)：agent 改在回覆中直接提問
- agent 讀到的 GitLab 留言與描述去掉 HTML 標籤、HTML 註解、圖片與多餘空行 (code block 內不動)，review bot 的長留言佔用的量大幅減少
- agent 容器的 git 輸出預設精簡：`git log` 一行一個 commit、`git status` 短格式、fetch 精簡、不印提示；新增 alias `lg`、`ds`、`ss`、`bl`
- agent 收到的 uran MCP tool 結果改為精簡文字 (`key: value` 與表格行，去掉空值)，不再是 JSON
- agent 的 Bash 輸出上限 15000 字元、MCP tool 輸出上限 12000 token，減少用量

### Removed
- **不相容**：移除 Auto (`uran auto`、WebUI 的 Auto 頁與設定、Agent 的規則、並行數與每個任務的分鐘數、`[auto]`)：core 不再自動開始任務，GitLab 的觸發只建立任務，由你指派並「開始」，或在對話中請 Agent 接手；`settings.toml` 以遷移 `2026121401_remove_auto` 自動移除舊設定
- agent image 移除 rtk：它以 PreToolUse hook 改寫每個 Bash 指令，需要 98 條 `rtk` 前綴的鏡像 deny 規則，建置時從 `github.com` 下載；實測省下的多為 `grep`、`cat`、`git diff` 等讀程式碼的輸出，壓縮可能讓 review 漏看

### Fixed
- 修正 uran 的輸出被提早關閉 (例：`uran status | grep -q`) 時 panic：改為安靜結束 (exit code 141)
- 修正 WebUI 與 `uran task add --mr|--issue` 指定的 MR、Issue 任務沒有觸發者，claim、checkout、留言、push 一律被拒絕 (觸發者「不在信任的使用者」)
- WebUI 停止暫時轉送時，若同一個主機 port 有等待中的永久轉送，會誤刪永久設定而暫時轉送繼續執行；現在兩者分開停止
- 修正 WebUI 沒有對話時先輸入第一句再按「新對話」，已輸入的文字被清空
- WebUI 的訂閱配額在只用對話或任務回合 (沒有開 `uran agent`) 時也會更新：改讀回合輸出的 `rate_limit_event` (headless 的 Claude Code 不執行 statusLine)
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
- `read_mr` 讀 `gitlab.exclude` 的專案時仍先請使用者核准，核准後才拒絕
- 帶核准的 `claim_task` 在核准剛好失效時回錯誤，任務卻已被 claim
- 任務被取消或轉移後，執行中的任務回合不會停止
- done 的 todo 算進每個 Agent 200 筆的上限且永不清理，長期使用後無法新增
- Agent 改名後提問、用量與任務回合紀錄仍是舊名
- `uran logs -f` 遇到輪替時，漏掉舊檔在輪替前最後寫入的內容
- 轉移任務後仍是對方 claim 中，對方沒有 session 時沒人會接手；改為回到等待中並指定給對方
- 很晚才核准時，agent 剩下的使用時間不足；核准後的有效期改為從核准時起算 24 小時
- WebUI 任務詳情只顯示最舊的 500 筆事件；改為最新的 500 筆，並標示省略的筆數
- 刪除 Agent 後，它等待中與已核准的核准仍可核准、使用，同名重建的 Agent 也能用掉
- WebUI 的核准頁、任務頁 (含任務面板的事件) 不會即時更新，CLI 或其他分頁處理過、已到期的核准仍留在畫面上
- WebUI 鈴鐺沒有列出 agent 等待回答的提問；現在列出數量，「回答」開最早提問的任務
- WebUI 開啟任務面板時，清單中不受信任任務的 `untrusted` 標記被隱藏
- WebUI 部分說明以段落顯示 (已移除的 Agent、任務面板的按鈕、Environment 的刪除限制、待辦)，改放在說明 icon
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
- 修正 daemon 重啟時停掉剛開始的回合，以及 agent 自己含 `uran chat ` 字樣的指令
- 修正把完成的 todo 改回未完成時不受 200 筆上限限制
- 修正 WebUI 新增私有上游失敗時，被覆寫的同名秘密沒有還原
- 修正對話的事件檔到達 16 MiB 後回合繼續執行卻不記錄輸出：改為停止回合並寫明原因
- 修正 30 天沒有活動的對話一關閉就被刪除，以及對話總量超過 2 GiB 時只刪已結束的對話
- 修正 Environment 改名後它的對話不能接續；第一回合在建立 session 前失敗時之後的回合都 resume 失敗
- 修正對話清單與等待中的任務超過上限時沒有提示；變更分頁的 diff 超過 2 MiB 時整個失敗
- 修正常駐的 daemon 跨過夏令時間切換後時間差一小時
- 修正狀態 label 可能停在舊狀態、固定通知被誤判為重複而不發出
- 修正短 SHA 的網址無法加入 Claude 設定；`read_mr` 以 id 與路徑各問一次就要核准兩次
- 修正 push 的秘密掃描超過 64 MB 就失敗：改為串流掃描，合計上限 4 GiB
- 修正 mirror 無限累積 MR ref 與 loose object；mirror 頁在大 mirror 上卡住
- 修正 `gitlab_list` 的 `kind: projects` 列出範圍外的專案；條款判斷誤算沒有開啟的類型的名單
- 修正 WebUI 轉送停止或到期後長連線不中斷、無法立即重開同一個 port
- 修正 Portia 的私有上游以解析到本機或 metadata 位址的 DNS 名稱設定時可以連線
- 修正當機、重開機後殘留的鎖檔或 session 紀錄讓 `uran start`、`stop`、`down` 卡住：全域鎖改用 flock，session 比對程序的開始時間 (升級前先 `uran down`：舊版的鎖與新版不互斥；退回舊版時刪除 `~/.uran/state/uran.lock`)
- 修正把 Agent 移到其他 Environment 後，舊 session 的申請套用到新的 Environment
- 修正 review checklist 在目標分支前進後列出別人的變更 (改以 merge-base 比較)
- 修正 push 後總覽仍顯示未推送、agent 的 `git fetch origin` 拿不到剛推的分支
- 修正 WebUI 任務清單只篩選最新 200 筆、無法開啟較舊的任務
- 修正 WebUI 編輯 Agent 的檔案時可能蓋掉 Agent 剛寫入的內容
- 修正慢的操作 (Claude 設定、marketplace、稽核) 可能佔滿 WebUI 所有連線名額
- 修正沒有預設 agent 容器時系統頁沒有主機統計；RAM 上限改依各 Environment 計算
- 修正格式整理把 `-0` 改成 `0`、破壞清單內的程式碼區塊
- 改善長對話開啟後的捲動與即時更新的重新連線

## 較舊的版本

0.2.0 以前見 [CHANGELOG-archive.md](CHANGELOG-archive.md)。

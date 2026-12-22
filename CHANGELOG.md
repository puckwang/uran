# Changelog

本專案的所有重要變更都記錄在此檔案。

格式參考 [Keep a Changelog](https://keepachangelog.com/zh-TW/1.1.0/)，
版本號遵循 [Semantic Versioning](https://semver.org/lang/zh-TW/)。

## [Unreleased]

### Added
- `uran-sinks`：Python 的 `config`、`crypto`、`xss` 類別 (例如 `verify=False`、`hashlib.md5`、`mark_safe`)
- WebUI 的 GitLab 卡片與詳細可用 ☆ 追蹤；Pipelines 分頁可重新整理
- `uran task show <id>`：任務的內文、結果與最近的事件

### Changed
- WebUI 對話往上看時右下角顯示「回到最新」，有新內容或等你回答時標出；送出訊息後自動捲到最新；螢幕閱讀器會讀出新的回覆
- WebUI 的設定、Agent、Environment 與 Claude 檔案有未儲存的修改時，換頁 (含頂列、左側清單與上一頁) 都先確認，重新整理由瀏覽器提醒；以前只有設定的左側選單會問
- WebUI 手機上的小型按鈕與圖示按鈕 (含總覽卡片的核准、拒絕) 點擊區至少 44 px
- WebUI 移除網路白名單、套件白名單的項目前先確認，並列出名稱
- WebUI 建立任務後顯示任務編號與連結；核准的剩餘時間自動倒數，剩不到 10 分鐘時標色
- WebUI 的 GitLab 搜尋在停止輸入後才查，不再每個字查一次；操作送出中時停用其他按鈕，並標示是哪一個在執行
- `uran status` 顯示 portia 的健康狀態 (稽核寫不進去時為 unhealthy)
- 批次分派：Agent 連續 2 次很快以錯誤結束 (例如配額用完) 時暫停它的佇列並通知，不再把整批任務標為 failed
- Agent 回報錯誤而失敗的回合附上原因 (例如 usage limit)
- `uran approval approve`、`deny` 說明核准為何不能決定 (已決定、已用掉、逾期、任務已取消)

### Fixed
- Bash 規則的指令解析：`uran-bg start <名稱> --` 之後的指令與 npm 的縮寫、別名 (`npm publis`、`npm add-user`、`npm set registry`) 不再繞過 deny、ask 規則
- GitLab 留言與修改建議：程式碼區塊內 `//`、`/*` 開頭的行不再多一個空白，套用建議後縮排正確
- 自訂的 `core.excludesFile`、`core.attributesFile` 目錄不存在或寫不進去時，容器不再啟動失敗；檔尾沒有換行時不再接壞最後一條規則
- 取消過的 GitLab 任務由 WebUI 重新開啟後再取消，GitLab 上會標示已取消
- Agent 改名或刪除後，指定給它的已結束任務送回佇列時不再沒有人能接；總覽的執行時間跟著新名稱
- 總覽的「核准平均」不再計入自動核准的 0 秒
- 以舊的 `tasks.db` 備份還原後，WebUI 看得到對話之後的訊息；清理中斷留下的對話內容 30 天後刪除
- 「讓 Agent 修改 Claude 設定」套用後，Environment 刻意設定、和全域相同的值不再消失
- WebUI 追蹤的 GitLab 項目：看過的動態不再因較慢的輪詢又出現
- 選用的 db：agent 的帳號不能再連 `template1` (只對新建立的 volume 生效)
- 各服務的容器 log 有大小上限 (10 MB)，不再占滿 Docker 的磁碟
- WebUI 的 GitLab 操作在 GitLab 回應慢時，不再已送出卻顯示逾時，以致重送造成重複留言
- 刪除 Agent 時設定存檔失敗，不再把它的對話全部封存
- 核准後自動接續的回合不再重新命名對話
- 閒置的 Environment 停止前重新確認，不再中斷剛開始的對話、任務回合或 `uran agent`
- `uran forward` 執行期間，default Environment 不再因閒置被停止
- WebUI 改名 Environment 後，它的轉送不再連到舊名稱的容器而失敗
- `uran status`：「讓 Agent 修改 Claude 設定」開啟時不再顯示 mounted read-only
- `uran claude add`、`update`、`remove`、`uran agent --edit-claude` 與套件學習模式不再蓋掉 WebUI 同時存的設定
- `uran agent`、`uran start` 等其他 uran 指令結束後以最新的設定啟動，不再用等待前的設定
- `uran claude add`、`update`、`remove` 寫入主機稽核；`uran env set`、`uran config set`、`uran package learn start` 的放寬在稽核記 `loosening`
- 「讓 Agent 修改 Claude 設定」期間改了全域設定 (例如收回一條 allow) 時，提案不再把舊的全域值寫進 Environment
- 「讓 Agent 修改 Claude 設定」的開啟、結束、檢視被拒絕時不再留下稽核
- WebUI 儲存 Environment 的網域、套件等設定時，不再以頁面載入時的內容蓋掉 CLAUDE.md
- WebUI 主機稽核：agent 取的分支名稱含 `result=ok` 等文字時，不再蓋掉 GitLab 操作的真正結果、op 與任務編號
- WebUI 用量分析頁不能捲動、沒有留白；篩選改用共用元件，換期間後不再以看不到的 Agent、模型篩選，讀取失敗可重試，趨勢圖加圖例
- WebUI 手機：稽核紀錄的分頁下拉被蓋住，任務狀態、「允許」被拆成直排，已處理核准的時間被切掉，輸入框不到 44 px
- WebUI 的 ⓘ 說明被畫面或捲動區裁掉；Environment 卡片的轉送按鈕被切掉；長標題沒有省略號
- WebUI 送出新對話後馬上再開「新增對話」時，輸入框一直停用；開始對話期間離開或取消時不再被拉回，改以通知附連結
- WebUI「立即開始」讀不到對話清單時顯示錯誤並可重試
- WebUI 新增 Claude 項目時取消取得，下一次「新增」不再出現已取消的預覽
- WebUI 放棄變更後馬上按上一頁時，草稿不再重新出現，之後的修改也照常提醒
- WebUI 待核准的 GitLab 操作 (開 MR、修改 MR 或 Issue、留言等) 顯示中文名稱，對外寫入的標為中風險
- WebUI 焦點在分頁列時，Alt+←→、Cmd+←→ 不再被攔下
- WebUI Agent 頁存完 CLAUDE.md 或 Tool 權限後馬上接著編輯，不再誤報檔案被改過，下一次存檔也不再被拒絕
- Bash 規則的指令解析：`bash << EOF` (`<<` 後有空白)、`git -C <目錄> push --force` 等帶全域選項的 git、`coproc`、`function`、`trap`、`find` 的第二個 `-exec` 不再繞過 deny、ask 規則；註解與單引號內的文字不再造成不必要的詢問
- Bash 規則的指令解析改依 bash 的語法：heredoc 的結束標記、`$((1<<2))`、`$'a\''`、`script`／`taskset` 等包裝指令、由 stdin 讀指令的 `source` 不再繞過 deny、ask 規則；加引號的 heredoc 內文、commit 訊息的 `1)`、跳脫的反引號與算術不再造成不必要的拒絕或詢問
- Bash 規則的指令解析：`git push -fu`、`git push origin x --delete`、`git clean -xfd`、`git reset -q --hard`、`npm --silent publish`、`cargo +stable publish`，`xargs` 補上的參數，以及 `git submodule --quiet foreach`、`git difftool -x`、`git -c core.pager=…`、`npx -c` 內的指令不再繞過 deny、ask 規則
- Bash 規則的指令解析：`command -v bash`、`bash --version` 與 `git add src/{a,b}.ts` 這類沒有規則的子指令不再詢問或拒絕
- 主機稽核：daemon 與 CLI 同時寫入時，兩筆不再接在同一行而無法解析
- WebUI 總覽：任務取消或 Agent 刪除而撤銷的核准，不再一直標「等待核准」、也不算逾期；核准後沒用到的仍算已處理
- WebUI GitLab 頁：由 WebUI 或 `uran task add --mr`、`--issue` 指派的任務也顯示在清單、追蹤與 uran 分頁，進行中時不能重複勾選；任務很多時清單載入較快
- `uran-sinks`：MR 內的 `.gitattributes`、`.ignore`、`ast-grep-ignore` 註解、不是 UTF-8 的檔案不再讓結果漏列；`--diff` 改和分歧點比，不再列出基準分支上別人的變更；路徑含 `..` 時不再一律回報 0
- `uran-sinks --diff`：新增的 `++ i;` 不再讓同檔後面的變更漏列；檔名含空白的已追蹤檔案、變更檔案很多時不再失敗
- `uran-sinks`：C# 的泛型呼叫 (`SqlQueryRaw<T>`) 與 `HttpClient c = new()`、Python 的 import 別名與 `execute(text(f"…"))` 不再漏列；C# 的 `@"…"` 不再當成非固定字串；太大而沒掃描的檔案會列出
- 多個 Environment 同時啟動，或 agent home 留有殘留的 `.gitconfig.lock` 時，容器不再啟動失敗
- `uran-bg stop`：啟動的程式先結束、子程序還在時照樣結束整個 process group，不再留下佔用 port 又停不掉的程式
- `uran claude add`、`uran agent --edit-claude`：skill、command 內文會執行的 `` !`指令` ``，與 `settings.json` 的 `autoMode`、`subagentStatusLine`、`gcpAuthRefresh` 列為會執行程式或放寬權限的變更
- `uran package upstream add`：拒絕其他 Environment 的服務、uran 的容器名稱與 agent 網段
- 用量回報的 hook：transcript 刪除後，記錄已讀行數的小檔一併清理，不再無限累積
- 用量回報：一回合用了多個 model 時 token 各記到自己的 model，不再全部算最後一個；同一則訊息跨兩次回報不再重複計；tool 輸入或回應超過 1 MiB 時不再漏計
- 權限模式「通知」：hook 送出的指令與路徑被誤換成空白，通知比對不到規則
- 稽核的 hook：tool 輸入或回應超過 1 MiB 時不再漏記或誤記成拒絕
- `uran-bg`：不同 Environment 的同名工作不再互相覆蓋而停不掉；容器重啟後 pid 被重用時不再誤判為執行中、誤停別的程式
- `uran task add --mr`、`--issue` 建立的任務也算進行中：同一個 MR、Issue 不再有兩個任務，GitLab 上的新觸發併入它
- 取消後重新排入的任務再提問時，舊的問題作廢，不會同時有兩個未回答的問題
- Agent 改名後，排隊中的批次分派與 `tune_self` 的每日次數跟著改名
- Thread 回報 `review_ready` 後又回報 `blocked` 時，不再進入待審查
- `gitlab.mr.comment_draft` 開啟後立即生效，不必重啟 daemon
- `tasks.db`：升級前的備份中途被中斷時，下次會重新備份才升級；開啟時不再多取寫入鎖，依任務查詢加上 index
- 對話的事件檔寫入失敗 (例如磁碟滿) 後，下一筆事件不再一起遺失
- WebUI「開始」的任務回合不算執行中的 session，因此容器閒置停止或 daemon 換版時被中斷
- WebUI「開始」你建立的任務時 Agent 看不到內文；`list_tasks` 對自己 claim 中、你建立的任務附上 `body`
- 立即開始可以接續在 Thread 上而蓋掉 Thread 自己的任務；現在拒絕，選單也不再列出 Thread
- 錯誤訊息要你執行已移除的 `uran auto stop`；改為 `uran chat stop <id>` 或 WebUI
- 對話按「停止」後，先前排入的訊息仍自動送出
- 同一回合兩個權限詢問接連出現時，已允許的那一個可能被當成拒絕；逾時不再告訴 Agent 是你拒絕的
- 主對話代核准的通知寫不進去時，核准仍在 30 秒後生效
- `gitlab.approval.comment = ask` 時核准摘要默默截斷長留言：超過 1500 字元的拒絕，程式碼行的留言列出 `檔案:行`
- `create_mr` 的核准摘要沒有專案路徑、目標分支與描述
- `push`、`create_mr`、`mr_update` 帶別的專案的任務時，可用在已移出範圍或排除的專案；已核准的回覆在送出前也重查範圍與觸發者
- 只帶 `approval_id` 重送 `push` 時，別的對話可以用掉 Thread 的核准
- 由你指定的 MR 以 `request_related_mrs` 接手相關 MR 後不能留言；相關 MR 已指定給別的 Agent 時說明是誰
- `transfer_task` 等核准時不再要 Agent 重送；撤回先前的 approve 失敗時告訴 Agent；`comment_on` 存成 draft 時通知你
- `spawn_thread`、`claim_task`、`transfer_task` 等 GitLab 或容器時，其他 Agent 的 tool 沒有回應
- Thread 的 clone 失敗後，它的任務仍綁在那個專案；不帶任務的 `push`、`fetch_repo` 的稽核補上專案與任務
- `draft_issue` 的秘密檢查可用 `%XX` 編碼繞過；`tune_self` 設成相同的值不再用掉每日次數
- Agent 改名失敗 (例如目的資料夾已存在) 時，它的對話已全部封存
- `gitlab.mr.large_mr = skip` 時，daemon 重啟或存檔 GitLab 設定後又在 MR 留一則相同的略過通知
- 大 MR 的確認被拒或逾期後重新排入的任務，Agent 一提問就被關閉
- GitLab：bot 的 To-Do 有 commit 留言的 @bot 或群組層級的項目時，輪詢整個失敗、不再收到任務
- GitLab：MR、Issue 超過 500 個討論串時保留最新的；觸發的留言一定放進 `CONTEXT.md`，也能回在它的 thread
- `checkout`、`fetch_discussion` 不再把 Issue 的 internal note 寫進 `CONTEXT.md`、`DISCUSSION.md` (觸發的 thread 是 internal 時保留)
- `CONTEXT.md`、`DISCUSSION.md` 的留言改依時間排序；以前依討論串，舊 thread 的新回覆排在前面，超過總量時先被略過
- 交給 Agent 的留言：較長的 code block 內的 ``` 不再提早結束 block；HTML 表格同一列的儲存格以 `|` 分開
- 既有 repo 有排除的 Claude 設定而無法 `checkout`、`clone` 時，錯誤說明是哪個檔案，或是檔案太多
- 刪除 mirror 途中容器停止時，留下的資料夾不再一直佔用空間
- 私有 npm registry 的 tarball 檔名帶 scope 時 (例如 GitLab) 下載被拒 (403)
- `read_threads` 拒絕任務建立後才改成機密的 Issue，並濾掉 Issue 的 internal note
- GitLab 逾時或 5xx 時不再發出重複的通知與審查完成留言；刪除 draft 重試後不再誤報失敗；狀態 label 的重送不會與上一次同時執行
- 加入 GitLab 的 skill、plugin 時，讀取檔案遇到限流會重試
- `gitlab.approval.push = "ask"` 時，GitLab 已是同一個 commit 的 push 回報已是最新，不再是錯誤
- 測試報告缺少 classname 時 `read_reports` 失敗
- 等核准期間 daemon 重新啟動時，agent 接著等，不再以錯誤結束並遺失核准編號
- WebUI：中文標題的 MR 無法切換 Draft
- WebUI：diff 或留言很大的 MR 不再中斷與 oberon 的連線；討論截斷時仍可讀下一頁
- daemon 重新啟動後，已處理過的 label 項目不再佔用每小時 20 個的額度
- `@bot.xxx` 這類別人的帳號不再被當成提到 bot
- 稽核頁可以搜尋與顯示 `⚠️` 等 emoji
- WebUI 全部對話展開很多已封存的對話時，未封存的清單被壓到看不見、已封存的捲不到底
- WebUI 對話的右分割在較窄的視窗把主對話擠到看不見；改為主對話至少留 480 px
- WebUI 權限詢問的按鈕在右分割與手機上文字溢出、對話多出橫向捲軸；「顯示全部」折成兩行；手機上 CLAUDE.md 與 Tool 權限的編輯區超出螢幕
- WebUI 對話輸入框的草稿換頁後不見；送出後接著打的字被清掉；長段落自動折行時輸入框仍只有一行高
- WebUI 對話停在底部時，輸入框變高或 Thread 卡片展開後最新內容被遮住
- WebUI 權限詢問按延長選項時轉圈的是「允許」；權限詢問、Permission mode、丟棄變更的說明改為實際行為 (任務回合會在對話中詢問，不受信任的任務一律拒絕)
- WebUI 開啟已刪除的對話時只顯示「…」與「沒有內容」；新增對話在 Agent 清單讀取失敗時一直載入中 (改為顯示錯誤與重試)，沒有 Agent 時連到新增 Agent
- WebUI 多個視窗的未讀標記不同步，後存的視窗會蓋掉另一個的已讀紀錄
- WebUI 左側對話清單篩選的 Agent 刪除或改名後，清單一直是空的
- WebUI Agent 頁在其他區塊儲存時，看不到區塊外的欄位錯誤 (改為切到出錯的區塊)；儲存 CLAUDE.md 後接著打字會誤報檔案被改過而無法儲存
- WebUI 設定：取消待確認的變更會清掉同頁其他未儲存的修改；新增套件的生態系下拉選了又打開；登入紀錄與 session 讀取失敗顯示成沒有資料；學習模式的剩餘時間與狀態不更新
- 「讓 Agent 修改 Claude 設定」：一個 Environment 的設定檔壞掉時，其他 Environment 照常到期收回；讀回失敗時重試，不再變成沒有提案的檢視；等待開啟時也不能刪除或改名；開關與 daemon 的推進不再互相覆蓋
- `uran env claude <名稱> review` 保留換行，不再擠成一行
- Environment 改名或刪除中途失敗時，它的 CLAUDE.md 與 settings.json 會還原
- `uran config edit claude|claude-settings` 不再蓋掉編輯期間 WebUI 或 `uran claude add` 存的變更 (編輯內容留在 `.rejected`)
- WebUI 稽核頁：agent 以 MCP tool 與 daemon 自己做的變更，來源不再標成 CLI
- WebUI 重新連線 (例如更新憑證) 後，之前在網頁設定的新秘密仍會遮蔽
- WebUI 回答已回答或已取消的問題失敗時，不再留下回答的稽核
- WebUI 的 GitLab 頁在合併、留言後不再短暫顯示寫入前的內容
- WebUI 總覽的 GitLab 活動：`comment_on`、`list_mrs`、`list_issues`、`fetch_repo` 不再算在「其他」；安全事件顯示超過每分鐘上限的登入失敗
- 自動刪除 mirror：workspace 有讀不到的目錄時整次不刪
- Claude Code 必要的網域 (`api.anthropic.com`、`platform.claude.com`) 不能從白名單移除 (與暫停相同)
- `uran config set`、`uran env set` 要求 `--yes` 時，說明實際放寬的項目；`uran web open` 開不了瀏覽器時仍印出網址
- WebUI 按 Esc 一次關掉好幾層：收起 ⓘ 提示時不再關閉所在的對話框或側邊面板，關閉抽屜內的選單時抽屜留著；側邊面板內正在輸入時 Esc 不關閉面板
- WebUI 稽核的 GitLab 操作：沒有值的欄位不再顯示 `null` (例如成功的操作寫「原因：null」)，Issue 改用 `#` 編號；清空關鍵字或事件時立即取消篩選，不必再按 Enter
- WebUI 深色主題的紅色按鈕、對話送出鈕與待處理的標記對比不足；審查回覆看不出目前是預覽或編輯
- WebUI 用量分析：篩選後「依模型」與匯出仍是全部的資料；趨勢與依 tool 標示不受篩選影響。點 session 標題後捲到頁尾的詳細
- WebUI 左側的「已封存」只列前 40 段，之後的看不到
- WebUI 清單讀取失敗時顯示「沒有資料」(例如誤以為沒有待核准)；改為「讀取失敗」與重試。總覽的 Portia、Repo widget 讀取失敗時以 `!` 顯示原因
- WebUI 核准頁篩選的類型或 Agent 處理完後，篩選框變空白、其他待核准被隱藏；瀏覽器封鎖通知時「核准通知」打不開也沒有說明；draft note 讀取失敗後沒有重試
- WebUI 的 GitLab 詳細：換分頁或討論換頁失敗時，打到一半的留言不再消失；讀取失敗可重試，沒有資料時會說明
- WebUI 的 GitLab 卡片：操作後第一頁的卡片會更新；選滿 50 個時不再改動已選的項目
- WebUI 的 GitLab 分頁列可用方向鍵切換
- Portia 的稽核檔寫入失敗一次後，套件請求不再永久被拒：補寫成功後自動恢復，之前仍全部拒絕
- `uran package allow` 等重建 portia 時，還在下載的大檔也留下稽核紀錄 (`stream-interrupted`)
- 私有 NuGet registry 連不上時，同時的請求共用一次失敗，不再排隊各等一次逾時；有兩個以上的 npm 上游時不再為每個套件檔重查擁有者
- GitLab：留言、開 MR 等寫入送出後逾時、中斷或回 500 時，說明可能已經處理，不再讓 agent 以為失敗而重複送出
- GitLab：oberon 重建後，之前處理過的 label 項目不再佔用每小時 20 個的額度，也不再每次輪詢都重查 label 事件
- WebUI 追蹤的 GitLab 項目：一個專案讀不到時，其他專案照常更新
- WebUI 編輯 GitLab 描述時，內容有被移除的不可見字元 (例如組合 emoji) 會先提示；pipeline 的 job 超過 100 個時標示還有更多
- 稽核的套件請求：Portia 放行但失敗的 (例如上游 502) 不再顯示為允許，改為列出原因，並顯示 Environment
- 等使用者回答權限詢問時，與 core 的連線短暫中斷不再直接判為拒絕
- 送出審查 (`review`) 與 `comment_on` 等 GitLab 較久時不再提早逾時
- `read_reports` 沒有 pipeline 時明確回報 `none`；`mr_versions` 不再說截斷的部分可用 `read_mr` 取得
- miranda、oberon 接受 core 的連線失敗一次後，不再永久停止接受
- GitLab 操作在 oberon 未連線、限流等確定沒有送出時，不再用掉核准；重試已送出的留言、`create_mr` 時告訴 agent 上次的結果
- Thread 有主對話排入的一句時，你送出的訊息不再讓那句消失
- Thread 的任務已取消時，送訊息給它會說明要先重新開啟任務，不再開始後立即停止
- 停止 Thread 後，主對話先前排定的代核准不再生效
- 一個 Environment 等容器啟動時，不再擋住其他 Environment 的 Thread、代核准與任務取消
- 對話回合剛開始時按「停止」不再無效
- 核准被拒絕或逾期後，GitLab 不再一直標 `agent::awaiting-approval`；任務無法開始時標 `agent::needs-human`
- 大 MR、任務鏈的核准在放行中途被中斷時，任務不再一直保留
- 任務回合結束時資料庫忙碌，任務不再一直停在 claimed
- Thread 內的 `link_repo` 用 Thread 的任務，不再留下沒有結束的 repo 任務
- 「讓 Agent 修改 Claude 設定」取消或沒有開始時，不再因殘留的提案而不能刪除、改名 Environment
- 套件學習模式結束時別的 uran 正在執行，不再誤報 portia 重啟失敗

## [0.5.0] - 2026-12-22

### 升級注意
- GitLab 的觸發者與信任的使用者拆開，升級後觸發者是空的：在設定好之前，GitLab 上 @bot、觸發 label、指派都不會建立任務。用 `uran config set gitlab.trigger_users <你> --yes` 或 WebUI 的「設定 → 任務佇列」設定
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
    - 觸發者：@bot、觸發 label、指定 reviewer、指派會建任務，@bot 的留言是對 agent 說的話；預設沒有人
    - 信任的使用者：只讓內容可信 (建立者、背景討論)，@bot 的留言也只當參考，不能觸發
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
- **不相容**：`agent.memory` 需要單位 (k、m、g) 且至少 512m；`gitlab.comment_prefix`、`comment_suffix` 不可有 @mention、`&`、圖片，HTML 只限 sub、sup、b、i、em、strong、small、br。不符合時所有指令拒絕執行，需手動修改設定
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

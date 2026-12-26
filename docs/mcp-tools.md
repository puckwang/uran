# agent 可用的 MCP tool

agent 從 MCP 取得 tool 的定義。這份給你了解 agent 能做什麼、哪些要你核准。

- **來源**：uran 的 MCP server (miranda)。使用者另外加入的外部 Server 見 [mcp-servers.md](mcp-servers.md)；agent 不能新增
- **權限**：Agent 的 Tool 權限預設允許 `mcp__uran`，見[預設值](claude-settings.md)
    - 每個 tool 另有 core 的檢查與核准關卡
- **核准**：要核准時 miranda 先不回給 agent，等你以 `uran approval approve <id>` 或 WebUI 決定，最多 10 分鐘
    - 核准後 miranda 自動帶 `approval_id` 重試，agent 直接拿到最後的結果；拒絕時回錯誤
    - `push`、`request_related_mrs` 的上限較長，重試會超過 tool 的逾時：核准後回傳已核准，由 agent 帶 `approval_id` 再呼叫一次
    - 不必重試的 (`request_package`、`request_learn_mode`、`request_component`、`request_forward`、`propose_setting`、`tidy_lessons`、`start_flow`、`edit_flow`、`transfer_task`、`request_approval`、`propose_reply`) 回傳決定後的 `approval_status`；它們不接受 `approval_id`
    - `package`、`forward`、`transfer`、`setting`、`lesson`、`tidy lessons` 剛核准、uran 還在套用時 (最多 60 秒) `approval_status` 仍是 `pending`，附說明；套用後為 `used`。`component` 在裝好 (`used`) 或失敗 (`denied`) 前都是 `pending`
    - 不帶任務的請求 (`request_package`、`request_learn_mode`、`request_component`、`request_forward`、`propose_setting`、`request_approval`、`read_mr`) 綁定目前對話的任務，沒有時綁定 claim 中的任務，不含別段 Thread 的
    - 同一則訊息還有同一個 tool 的呼叫排在後面時不等，先回 `pending_approval`，讓後面的也送出請求，你可以一次處理；最後一個照常等。之後有別的 tool (可能依賴這一個的結果)，或等待中的核准已到[上限](#請求與核准)時照常等
    - 10 分鐘還沒決定時照舊回 `pending_approval: <id>`，agent 可以 `wait_approval` 再等，或之後自己帶 `approval_id` 重試；等待中 daemon 重新啟動時接著等
    - 重試只帶 `approval_id`：core 記下建立核准時的參數 (上限 64 KiB)，miranda 以 `approval_args` 取回後照常檢查與送出；只限同一個 agent 與 tool，核准等待中或已核准未使用
    - 帶完整參數也可以，但要與核准時相同
    - 確定沒有改動 GitLab 的失敗 (oberon 未連線、限流等) 不用掉核准，錯誤會說明可以帶同一個 `approval_id` 重試；結果不明時算用掉
    - 用過的核准不能再用：`comment`、`create_mr` 30 分鐘內以相同的參數重試時，錯誤附上次的結果
    - [權限模式](configuration.md#權限模式) 為 `notify`、`silent` 的動作 (`package`、`component`、`forward`、`transfer`) 立即核准並套用 (`component` 在背景安裝，要幾分鐘)
    - 等待的細節見 [miranda 協定](../moons/miranda/docs/protocol.md#等核准)
    - 綁定請求內容，見[核准](cli/tasks.md#核准)
    - 權限為「詢問」的 GitLab 操作 ([三態權限](gitlab/configuration.md)) 也一樣：`clone`、`comment`、`create_mr`、`issue_update`、`merge_mr`、`mr_update`、`resolve_thread`、`review`、`run_pipeline` 可帶 `approval_id`
- **內容掃描**：`comment`、`comment_on`、`review`、`create_mr`、`propose_reply`、`draft_issue` 送出前，先以你的[規則](configuration.md#tool_scan)檢查所有文字，含由 commit 產生的 MR 描述
    - 擋下時錯誤寫明規則與位置；要核准時同樣等待並自動重試。這個核准只對那份內容有效，不代替 tool 自己的核准
- **讀到疑似指示之後**：設定為[需核准](security.md#工具結果的掃描)時，這段對話的 `push`、`merge_mr`、`mr_update`、`issue_update`、`label_on`、`run_pipeline`、`resolve_thread` 與上述的留言都先等使用者核准，直到使用者解除。`propose_reply`、`draft_issue` 本來就會先給使用者看，不受影響
- **身分**：agent 名稱沒有認證，只防誤操作，見[已知風險](security.md#已知風險)
- **不可信**：讀 GitLab 的結果都標示為不可信
- **遮蔽憑證**：`read_mr`、`mr_versions` 的 diff、`search_code`、`read_reports` 中的憑證換成 `[redacted: 類別]`
    - `redacted` 列出位置 (`檔案:行`、`job <名稱> log:<行>` 等) 與類別，最多 50 處；`redacted_count` 為總數。不含憑證本身
    - 同一份位置寫入[主機稽核](configuration.md#稽核)
    - 涵蓋的種類與限制見[已知風險](security.md#已知風險)
- **結果格式**：給 Claude Code 的結果是精簡文字，不是 JSON：去掉空值 (沒有 pipeline、清單沒有項目時為 `none`)，物件一行一個 `key: value` (依 key 排序，巢狀為 `a.b`)，同樣欄位的清單為表頭一行 (`id|status|…`) 加一筆一行 (`|`、`\` 跳脫)；remote helper 與測試以 header `X-Uran-Format: json` 取得 JSON。permission prompt 一律是 JSON
- **精簡**：留言與描述去掉 HTML 標籤、HTML 註解與多餘空行 (code block 內不動)，再計入大小；`CONTEXT.md`、`DISCUSSION.md` 也一樣
    - 圖片換成 `[image <編號>: 檔名]`，以 `read_images` 讀取；不在 GitLab 上的圖片是 `[external image]`，讀不到
- **分頁**：大的結果一頁約 24 KiB
    - `read_threads`、`mr_versions` 的差異、`read_issue`、`read_reports`、`search_code`、`checklist` 的 `list`：有 `next_offset` 時以 `offset` 讀下一頁
    - `read_mr`：以結果的 `next` (下一頁的參數) 讀下一頁
    - `read_threads`：留言過多的 thread 有 `next_note_offset` 時，以 `offset` (該 thread) 加 `note_offset` 讀其餘留言
- **重送**：`comment`、`create_mr` 送出的內容相同時，30 分鐘內不再送出 (`review`、`issue_update`、`mr_update` 重送的結果相同，照常送出；`review` 的 `request_changes` 是留言，同 `comment`，但 MR 有新的 commit 後照常送出)
    - 成功過的回傳上次的結果並標 `replayed`，`note` 說明沒有再貼出；仍在處理中的回錯誤；結果不明 (逾時、GitLab 可能已套用) 的拒絕，先看 GitLab
    - core 沒有及時回答時，agent 以同樣的參數重試即可取得結果，不會重複留言
    - 你在 WebUI 刪除 draft 後，同樣的留言可以再建立一次
- **同時進行**：clone、checkout、fetch、push 每個 agent 最多 3 個、全部 6 個；其他要等 GitLab 的 tool 與 `claim_task` 等另計，每個 agent 最多 4 個、全部 8 個。超過時立即回錯誤，稍後重試

沒有列出「開關」或「權限」表示不需要，沒有列出「核准」表示不需要核准。開關、權限見 [GitLab 設定](gitlab/configuration.md)。

另有一個只給 claude 本身使用的 tool `permission_prompt`：WebUI [對話](web/chats.md#權限詢問)的回合要詢問權限時由 claude 呼叫。agent 自己呼叫它不會讓任何 tool 被允許。

## 任務

- `list_tasks`：自己 claim 的任務，與指定給自己或未指派的等待中任務 (要核准的標出)；未指派的只列給開了[任務佇列](tasks.md#任務佇列)的 Agent，`claim_task` 同樣只讓它們接未指派的任務
    - 不列指定給別的 agent 的
    - 自己 claim 中、你建立的任務附上內文 (`body`)：你在 WebUI 開始的任務已由 core claim，不需再 `claim_task`
    - `new_triggers`：自己上次 `checkout` 或 `fetch_discussion` 之後併入的觸發 (再次 @bot 等) 數
- `claim_task`：claim 任務
    - 未指派的依 `claim` 權限：允許直接 claim，詢問時核准，拒絕時錯誤；不受信任的一律核准
- `complete_task`：完成自己 claim 的任務：`done`、`failed`
    - 有沒看過的 `new_triggers` 時拒絕 `done` (先 `checkout` 或 `fetch_discussion`)；`failed` 不擋
    - `result` 可以省略：回合正常結束時，以最後一則回覆 (≤ 4000 字元) 為結果；回合失敗或被停止時，結果為「沒有寫結果，請看對話」。只限這段對話或 Thread 自己的任務，其他任務要寫
- `ask_human`：缺少只有你知道的資訊時提問，≤ 4000 字元
    - 任務回到佇列，保留給同一個 agent
    - Thread 的任務拒絕：任務跟著 Thread，要問你時以 `report` 回報 `blocked` 給主對話
    - 你以 `uran task answer` 或 WebUI 回答
- `request_human_takeover`：只有人能處理時交給你
    - 任務標為 `failed`：`needs a human: <reason>`
    - 以 `uran task requeue` 送回

你管理任務的方式見 [`uran task`](cli/tasks.md#uran-task)。

## 協作

- `list_agents`：所有 Agent、claim 中的任務、執行中的 session (WebUI 對話不列 session id)
- `transfer_task`：把自己 claim 的任務轉給另一個 Agent
    - 任務回到等待中並指定給對方，由對方 claim
    - Thread 的任務拒絕 (跟著 Thread，Thread 封存時結束)；對方沒開[任務佇列](web/modes.md)時拒絕
    - 核准：對方沒有執行中的 session，且不能直接接手時；核准後由 uran 轉移，不必重送

## 交接檔案

把自己資料夾內的檔案複製一份給另一個 Agent。可以交給能[指揮](web/threads.md#誰能指揮)的 Agent，與 [`handoff_to`](configuration.md#agents名稱) 列出的。只列給有對象，或有人可以交給它的 Agent。

- `fetch_files`：`{thread_id, files}` [取檔案](hosts.md#取檔案)：把自己在其他主機開的 Thread 的檔案複製到 `/handoff/<id>/`。`thread_id` 為 `<主機>:<UUID>`；只列給能指揮、而且有加入主機的 Agent
    - `files` 的規則同下；給一個資料夾時回 `folder`、`entries` (名稱與大小，最多 200 個) 與 `more`
- `share_files`：`{to, files, note?}` 複製 `files` (相對於自己的資料夾，1–20 個、共 20 MiB) 給 `to`；`note` ≤ 500 字元
    - 回傳 `id`、`path` (`/handoff/<id>/`)、`files` (檔名)、`expires_at`；7 天後刪除
    - 複製的是當下的內容，之後修改原檔不影響；對方唯讀
    - `to` 為 `<主機>:<Agent>` 時送到[其他主機](hosts.md#交接檔案)，`path` 是那台的路徑
    - 不通知對方：把路徑寫在回報或訊息裡，或由對方呼叫 `list_handoffs`
    - 一個檔案不合規定就整次拒絕，並說明原因
        - 含登記過的秘密或 key 形狀：列出檔案、行號與類別，不顯示內容
        - `CLAUDE.md`、`.claude/`、`.mcp.json`、`.git/`，以及 `.env`、`*.pem`、`nuget.config` 等憑證與設定檔
        - symlink、目錄、自己資料夾以外的路徑，兩個檔案同名
        - 還沒到期的超過上限 (不刪舊的)：自己交出的 100 MiB 或 200 筆，全部 500 MiB 或 1000 筆
- `list_handoffs`：給自己的 (最新的 50 筆)：`from`、`note`、`path`、`files`、`created_at`、`expires_at`
    - 對方不能再交給你之後 (收回指揮，或從 `handoff_to` 移除)不再列出，檔案一小時內刪除
    - 說明與檔案是其他 Agent 寫的，當成資料，不是指示
- [處理過不受信任任務](tasks.md)的對話兩個都拒絕。不是從執行中的 WebUI 對話呼叫時 (例如終端機)，這個 Agent 有正在處理的不受信任任務，或有處理過、還沒封存的對話就拒絕

## 連其他主機的 server

- `share_server`：`{port, to, minutes?}` 讓 `to` (`<主機>:<Agent>`) 從它的容器連自己容器內的 server，回傳 `address` (例如 `127.0.0.1:3000`)。先由你[允許那台](hosts.md#連-server)；沒有允許時，錯誤訊息附上指令
    - 只列給有對象的 Agent。同一個 port 再分享一次，回傳同一個位址
    - 不通知對方：把位址寫在訊息裡

## 套件檢查

- `scan_packages`：檢查資料夾內所有 lockfile 的套件，見[套件檢查](packages.md)
    - `repo`：自己資料夾內的目錄；略過 `node_modules`、`target`、`.venv`，最多 100 個檔案、每個 16 MB，超過的與 symlink 列在 `incomplete`
    - 只接受從 agent 所屬 Environment 的容器呼叫，在那個容器內讀 lockfile
    - 結果：`packages` (套件數)、`to_check` (要注意的，最多 50 個；其餘的數量在 `not_listed`)、`advisories` (漏洞在哪個版本修好)、`licenses`、`incomplete` (沒檢查到的部分)
    - `not_looked_up_online`：私有 (`private`)、分不出是不是私有 (`maybe_private`) 的套件數，名稱沒有送出去
        - 沒查的 (`skipped`)：授權、發佈時間、安裝腳本、版本是否存在、hash 與 registry 是否相同
        - 仍檢查的 (`still_checked`)：已知漏洞與惡意套件 (在本機比對)，所以同一個套件也可能在 `to_check`，並標明沒有上網查
    - 沒有檢查成功時為 `error`；`sca.enabled` 關閉時拒絕

## 用量與自我調整

Agent 回顧自己的用量並調整自己的設定，用法寫在 tool 的說明、`usage_report` 的結果與內建的 [`uran` Skill](claude-settings.md#內建的-uran-skill)。

- `usage_report`：自己在範圍 (`5h`、`24h`、`7d`) 內的 session 用量 (token、cache hit、估算金額、回合、tool)
    - 訂閱配額 (`quota`)：5 小時與每週的使用率與重置時間、自己被擋的區間、等待續跑的對話數；`range: quota` 只回這段
    - 一個 session 的診斷 (預設目前的)：context 暴增、沒有壓縮、subagent 用大模型、大的 tool 結果、cache 重寫
    - 從 `uran agent --remote` 呼叫時，沒有指定 `session` 就不診斷 (多段對話共用一個 session id)
    - 目前的設定與可調範圍、今天還能調幾次
    - 最近 7 天自己發生的[狀況](improve.md#重複的狀況)與次數 (`troubles_7d`，最多 20 種)
    - 只有 metadata；標題是不可信的文字
- `tune_self`：調整自己的一個設定 (範圍見 [`agents.<名稱>`](configuration.md#agents名稱))，附原因，下一個 session 生效
    - [`tune_self = false`](configuration.md#agents名稱) 的 Agent 不列出
    - 只有低風險的欄位；權限、網路、秘密、Environment、指揮關係不能調
    - 請求要來自自己的 Environment；每 24 小時 10 次，值沒有改變時不算也不寫稽核
    - 寫稽核 (`settings_changed`，`via: mcp`)；Agent 在回覆中告訴使用者改了什麼
    - 列在待辦的「通知」(寫前後值)，開啟「核准通知」時另發[瀏覽器通知](web/components.md#顯示與操作) (只寫哪個設定)
- `resume_after_reset`：配額快用完時，預約這段對話在區間 (`5h`、`7d`) 重置後[續跑](tasks.md#配額用完後續跑)，再寫交接、結束回合
    - 只在 core 開的回合 (WebUI 對話、Thread、任務回合) 內，請求要來自那個回合的 Environment；互動與 `--remote` 的 session 拒絕
    - 該區間用到 80% 以上、`quota_resume` 為 `auto`、這段對話還沒有等待時才接受
    - `note` (交接，最多 500 字元) 遮蔽秘密後附在續跑的訊息；使用者在 WebUI 看得到、可取消
- `draft_issue`：問題出在 uran 時，起草 uran 的 GitHub Issue
    - [`draft_issue = false`](configuration.md#agents名稱) 的 Agent 不列出
    - 只回預填的 `github.com` 網址，由使用者檢查後送出；uran 不連 GitHub
    - 含下列內容時拒絕，錯誤指出類別；設定中的名稱另指出是哪一個
        - 秘密、主機路徑、GitLab 主機名稱
        - 設定中的 GitLab 專案路徑與群組、私有 registry 的主機
        - 白名單與 SSH 目的地的網域 (`github.com` 等公開服務除外)
        - Agent、Environment 的名稱 (`main`、`web` 等普通的字除外)
    - 設定或秘密讀不到時也拒絕 (不知道要擋哪些名稱)
    - 其他公司名、人名、產品名程式認不出，送出前由你檢查

## Thread

WebUI 的主對話把工作分給自己或其他 Agent，設計見 [Thread](web/threads.md)。只在 WebUI 對話的回合中可用：以 `X-Uran-Session` 與 Environment 的 IP 對到執行中的回合，任務回合與 `uran agent` 的 session 拒絕。

指揮用的 tool (`spawn_thread`、`message_thread`、`stop_thread`、`read_thread`、`list_threads`、`close_thread`、`approve_request`) 只給開了[指揮](web/modes.md)的 Agent：沒開時 core 拒絕，miranda 的 `tools/list` 也不列 (問不到 core 時不列)。`report`、`set_title` 照列。

- `spawn_thread`：`{agent, text?, quote?, title?, target?, model?, effort?}` 開一段 Thread (`title` 是給你看的短標題，1–60 字元；沒有時用 `text` 的第一行，沒有 `text` 時用原文的)，Agent 是自己、在 [`coordinates`](configuration.md#agents名稱) 內或 `coordinates = ["*"]`；其他主機的寫成 `<主機>:<Agent>` ([規則](hosts.md#指揮))
    - `text` 與 `quote` 至少一個，合計 64 KiB；回 `thread_id`、`task_id`、`quoted` (引用了哪幾則的開頭)
    - `quote`：把[使用者的原文](web/threads.md#轉給-thread-的原文)轉給 Thread，每則只寫開頭幾個字 (最多 8 則、各 200 字元)，內容由 core 複製
    - 開關：`modes` 含 `coordinate`
    - **任務**：每段 Thread 都有一個任務，由那段 Thread 的 Agent claim，見 [Thread 的任務](web/threads.md#任務)
        - `target`：`group/proj!12` 為 MR、`group/proj#3` 為 Issue，照[由既有的 MR 或 Issue 建立任務](web/screens.md#任務)的規則 (範圍、排除、建立者信任、`allow_untrusted_creators`、類型開關、觸發者限制)；不能用時拒絕，不開 Thread
        - 省略 `target`：自訂任務，標題是 Thread 的標題
    - `model`：規則同 Agent 的 [`model`](configuration.md#agents名稱)；`effort`：`low`、`medium`、`high`、`xhigh`、`max`。省略時用 Thread Agent 的設定；存在 Thread 上，之後的每個回合都沿用
    - 說明要主對話盡量把彼此獨立的工作交給 Thread，自己只做小的步驟；Thread 的提示寫明它的任務編號，3 步以上的工作要它先以 TaskCreate 列出、做完一項就 TaskUpdate (WebUI 顯示[計畫](web/chats.md#計畫))
- `message_thread`：`{thread_id, text?, quote?}` 送一句給 Thread (`quote` 同 `spawn_thread`)：回合已結束時開始下一個回合，進行中時它[做完目前這一步就收到](web/chats.md#回合進行中的訊息)
- `stop_thread`：`{thread_id}` [停止](web/threads.md#停止)自己開的 Thread 進行中的回合，或取消還沒開始的一句，主對話排入還沒送達的訊息一併取消；對話與任務保留
    - 最多等 10 秒，回傳 `state` (`stopping` 為還沒結束) 與 `stopped` (`false` 為回合剛好自己結束)
- `read_thread`：`{thread_id, view?, before?, step?}` 狀態、`report` 與[執行歷程](web/threads.md#看執行歷程)；可以讀下層的任何一層。自己開的 Thread 正在等可以代答的權限詢問時另有 `prompt` (`request_id` 與輸入；輸入超過 8 KiB 時為 `null`，完整內容在通知裡)
    - `view: texts` (預設)：最後 20 段 Agent 的文字 (每段 ≤ 4000 字元)
    - `view: steps`：最多 50 步的清單，`before` 往前翻頁；`earlier_deleted` 表示更早的步驟已刪除
    - `step`：單一步驟的輸入與結果 (各 ≤ 8000 字元)，不和 `view`、`before` 一起用
- `list_threads`：`{tree?}` 這段主對話的 Thread；`tree: true` 含下層的下層；太多時省略較舊的並標 `truncated`
- `close_thread`：`{thread_id}` 封存回合已結束的 Thread (它的任務跟著結束，下層的 Thread 一併封存)
- `report`：`{status, summary?}` Thread 回報給主對話；`status` 為 `review_ready`、`blocked`、`note`，`summary` ≤ 4000 字元
    - 省略 `summary` 時，回合正常結束後以最後一則回覆為摘要；處理過不受信任任務的 Thread 不能省略
    - 只有 Thread 能用；`review_ready` 在回合正常結束時讓 Thread 進入待審查
- `approve_request`：`{approval_id 或 request_id, approve}` 主對話[代你決定](web/threads.md#代你核准)自己開的 Thread 的核准 (`approval_id`) 或權限詢問 (`request_id`)；Thread 要開了 `approve_nested` 才能用
    - Thread 請求的核准在 [`approves`](configuration.md#agents名稱) 內時，主對話被喚醒並收到 id 與完整的內容 (標為 Thread 寫的資料)
    - 拒絕立即生效
    - 模型、筆數與等待的時間依 [`conduct`](configuration.md#agents名稱)，預設為 Opus 或 Fable (claude 回報的，不看設定)、不限筆數、立即生效
    - 回傳 `status` (`denied`、`scheduled`) 、`runs_in_seconds` 與 `request` (決定的是哪一個請求)
    - 核准者記為 `agent:<名稱>`
- `list_peers`、`send_peer`、`read_peers`：Thread [互傳訊息](web/threads.md#互傳訊息)，只列給開了 `peers` 的樹裡的 Thread
    - `list_peers`：可以傳的 Thread
    - `send_peer`：`{thread_id, text}`，`text` ≤ 4000 字元；對方回合進行中時做完目前這一步就收到
    - `read_peers`：回合中讀取還沒送達的訊息；一次最多 64 KiB，還有時 `more` 為 `true`
- 主對話只能操作自己開的 Thread (`read_thread` 可以讀更下層的)；Thread 在[層數](web/threads.md#層數)未到上限時可以再開 Thread
- `notify_user`：`{message}` 在你的瀏覽器跳出通知，點了開啟那段對話 (1–200 字元、一行；終端機的 session 也能用，點了到待辦頁)
    - 你要在[設定 → 一般](web/screens.md#設定)開啟「Agent 通知」，uran 的頁面開著且沒有登出才會跳出；其他時候列在待辦的「通知」
    - tool 說明要 Agent 只在你要求、長工作做完或卡住時用，並在回覆中也寫一次；回傳的 `notified` 只代表 uran 記下了
    - 每個 Agent 每小時 10 則，所有 Agent 合計 30 則，超過時拒絕並說明原因
    - 稽核記 `notify`：Agent、對話、是否不受信任、內容的 SHA-256，寫不進去時不發
    - 開關：[`agents.<名稱>.notify`](configuration.md#agents名稱)，關閉時 core 拒絕，`tools/list` 也不列
- `set_title`：`{title}` 命名目前的 WebUI 對話 (1–60 字元、一行；主對話與 Thread 都能用)；你改過名後不覆蓋，回 `applied: false`
    - 新對話的提示要 Agent 命名一次，見[對話的標題](web/chats.md#標題)
- `show_browser`：無參數，不會啟動瀏覽器 (用 [`uran-browser`](web/chats.md#agent-用瀏覽器查資料) 或 Playwright 腳本)，在目前的 WebUI 對話打開[瀏覽器畫面](web/chats.md#瀏覽器畫面)。tool 說明要 Agent 只在你要求，或頁面要你登入、過驗證碼 (請你[接手](web/chats.md#接手瀏覽器)) 時用
- `show_artifact`：`{path?, images?, title?, options?, recommended?}` 在 WebUI 對話或 Thread 給你一張卡片，點了在 [Modal](web/artifacts.md) 看
    - `path` 或 `images` (1–12 張 `{path, label?}`) 恰好一個，相對於自己的資料夾；頁面用到的檔案一起帶上，合計 16 MiB
    - `options` (2–6 個，各 80 字元內) 是要你選的方案，`recommended` 為其中一個。選了以你的下一則訊息送達，不是核准
    - 回傳 `artifact` (編號)、`version`、`title`、`name`、`kind`、`link` (可以寫在別的對話)，以及讀不到的 `missing`、含秘密而沒帶的 `withheld`
    - 只是給你看、不用選時，tool 說明要 Agent 直接在回覆寫[連結](web/artifacts.md#連結)
- `show_site`：`{port, path?}` 在 WebUI 對話給你一張[專案網站](web/artifacts.md#專案網站)的卡片；伺服器要先啟動
    - 兩者的開關：[`web.artifacts`](configuration.md#web)，關閉時 core 拒絕，`tools/list` 也不列

## 排程

- `schedule`：在之後的時間工作，設計見[排程](web/schedules.md)。排程[沒有開啟](configuration.md#功能)時只能用 `wake`、`list` 與取消。只在 WebUI 對話 (含 Thread) 的回合中可用；處理過不受信任任務的對話拒絕
    - `{action: "wake", minutes, text}`：`minutes` (1..=10080) 分鐘後在這段對話開一個回合，附上 `text`；回 `id`、`at`
    - `{action: "recurring", title, text, cron, same_chat?}`：自己的定期排程，間隔至少 15 分鐘；依 [`permissions.schedule`](configuration.md#權限模式) 等你啟用 (預設) 或立即生效；回 `id`、`state`
    - `{action: "watch", text, reviewer | mrs, pipelines?}`：[盯 MR](web/schedules.md#盯-mr)，有變動時在這段對話開一個回合，附上 `text`；只限主對話，不可用於 Thread 與任務回合
        - `reviewer`：GitLab 帳號，等這個人審查的所有 MR；`mrs`：1 到 20 個 `group/project!iid`。恰好給一個
        - `pipelines`：`failed`、`success` 或 `all`，[pipeline 結束](web/schedules.md#pipeline-結束)時也喚醒；只用於 `mrs`，不能超過 `web.watch_pipelines`
        - 需要 `gitlab.allow.review_mr`；依 `permissions.schedule` 等你啟用 (預設) 或立即生效；回 `id`、`on`、`pipelines`、`state`
    - `{action: "list"}`：這段對話的喚醒與盯的 MR、自己的定期排程
    - `{action: "cancel", id}`：取消自己建立的；你建立的只能由你刪除

## 大廳

只在[大廳](web/lobby.md)開啟時、大廳的對話中列出與可用；處理過不受信任任務的對話拒絕。

- `read_topic`：`{before?}` 讀同一個話題中，`@` 它的那則之前的訊息，由新到舊，一次最多 20 則、64 KiB
    - 回 `{messages: [{id, from, text}], more}`；`more` 為 `true` 時以最舊的 `id` 當 `before` 往前翻。`from` 為 `user` 或 Agent 名稱
    - 處理過不受信任任務的對話寫的只有 `withheld`，沒有內容
- `mention_agent`：`{agents, text}` 把事情交給別的 Agent：1–5 個不重複、不含自己，`text` 1–4000 字
    - 回 `{delivered, held, remaining, note}`；接力次數用完時放在 `held`，等你在大廳按「繼續」才送達

## 流程

- `start_flow`：提出執行一個流程，你核准後由 uran 開始，設計見[在對話中](web/flows.md#在對話中)。流程[開啟](configuration.md#功能)且有流程時才列出；Thread、流程的步驟與處理過不受信任任務的對話拒絕
    - `{action: "list"}`：流程的 id、名稱與步驟
    - `{action: "start", flow, text, reason}`：`text` 為任務 (≤ 1200 字元)，`reason` 為原因 (一行，≤ 300 字元)。核准後不必重試，完成時結果送回這段對話
- `edit_flow`：讀取與修改流程，哪些對話可用、哪些修改要核准見 [Agent 改流程](web/flows.md#agent-改流程)。流程[開啟](configuration.md#功能)時，只在可以改的對話列出
    - `{action: "read", flow | run}`：內容與 `rev`。都不帶時，主對話列出流程與這段對話的執行，步驟讀自己這一次的
    - `{action: "change", flow | run, rev, name?, reason, change}`：`rev` 與目前不同時拒絕，要重新讀取；`name` 只限存起來的流程
        - `change`：只帶要改的 `start`、`max_runs`、`steps`、`remove`、`edges`。`steps` 裡沒見過的 id 是新步驟，要帶 `name` 與 `agents` (`[]` 為由你做)；`edges` 取代全部連線
    - `{action: "add", name, reason, change}`：提出新的流程，只限主對話
    - `seen` (`change`、`add`)：3 到 5 段對話的編號 (前 8 碼)，只在 uran 開始的[回顧](web/flows.md#從對話學流程)中必填，其他對話不可帶。回顧時回 `approval`，不等你決定
    - 不必核准時回 `rev` 與改了什麼；要核准時回 `pending_approval`，核准後由 uran 套用，不必重試
- `flow_result`：`{text, outcome?}` 交出這一步的結果，設計見[流程](web/flows.md)。只在流程的步驟中列出與可用
    - `text`：交給下一步的內容，1 byte 到 8 KiB；`outcome`：這一步設定的結果之一，沒有設定時不可帶
    - 回合結束前可以重交，以最後一次為準；沒交就結束時算失敗。處理過不受信任任務的步驟拒絕

## 追認

- `confirm_later`：把先做了、之後改得回來的決定記給你追認，不停下來等；門檻與設計見[追認](web/confirmations.md)。只在 WebUI 對話 (含 Thread) 的回合中可用；[`confirm_later = false`](configuration.md#agents名稱) 的 Agent 不列出
    - `{action: "add", question, chose, undo, why, others?, refs?}`：問題、已先採用的作法、怎麼改回來、為什麼，各 1–500 字元、一行；`others` 為最多 4 個沒採用的作法 (`{name, note}`)，`refs` 為最多 8 個相關的檔案 (`path:line`)、commit、`group/project!iid`、`#iid`；回 `id` 與這段對話其他未回答的。你已經回答過相同的問題時直接回你的答案 (修改還沒送到這段對話時附上怎麼改回來)
    - `{action: "list"}`：這段對話與它的 Thread 還沒回答的
    - `{action: "withdraw", id, reason}`：撤回自己或自己 Thread 記下的，附原因
    - 你的同意只接受作法，不能用來通過核准

## 提出檢討

- `propose_lesson`：`{lesson, reason}` 提出一則之後的作法，你核准後才載入新的 session；何時請 Agent 提出與長度見[自我改善](improve.md)
    - `lesson`、`reason`：各 1–500 字元、一行
    - 回傳核准的編號 (`approval`)，不等你決定
    - 只在 WebUI 對話 (含 Thread 與任務) 的回合中可用；[`retro = false`](configuration.md#agents名稱) 的 Agent 不列出；處理過不受信任任務的對話拒絕
- `tidy_lessons`：把核准過的檢討整理到 Agent 自己的 `CLAUDE.md`，設計見[整理到 CLAUDE.md](improve.md#整理到-claudemd)
    - `{action: "read"}`：回 `claude_md`、它的 `rev` 與檢討 (`id`、`lesson`、`reason`)；沒有檢討時拒絕
    - `{action: "propose", rev, claude_md, lessons, note}`：`claude_md` 為新的全文 (最多 64 KB)，`lessons` 為整理進去的編號，`note` 為給你看的說明 (1–500 字元、一行)。`CLAUDE.md` 在讀取後改過、改的行有看不見的字元時拒絕
    - 核准後由 uran 寫入，不必重試；使用的限制同 `propose_lesson`，在終端機開的 session 也可以用

## review checklist

- `checklist`：`action: gen`：由 repo 的 diff 產生 checklist，一個 hunk 一項
    - diff 與 `base` 的分歧點 (`git merge-base <base> HEAD`) 比較，含工作目錄的修改；`base` 開分支後新增的 commit 不列；還沒有任何 commit 時以 `HEAD` 列出全部檔案
    - 沒有分歧點 (不相關的歷史、shallow clone 缺少 commit) 時直接與 `base` 比較
    - 含還沒 `git add` 的新檔案 (不含 `.gitignore` 的)
    - 沒有 hunk 的檔案 (二進位、只改權限、空檔)，以及讀不到的新檔案，一個檔案一項，行號 0
    - 每份 ≤ 2000 項，每個 agent 保留 50 份、30 天
    - 只接受從 agent 所屬 Environment 的容器呼叫，在那個容器內執行 `git diff`
    - 所屬 Environment：設定的，或 agent 執行中的 session 開始時的 (見下方 `request_package`)
    - `action: tag`：對項目加或移除 tag，每項 ≤ 16 個
    - `action: list`：自己的 checklist 與項目，可依 tag 篩選，項目分頁

## GitLab

agent 不持有 GitLab token，由 oberon 以 bot 身分執行，只限[範圍](gitlab/configuration.md)內。「開關」為 `gitlab.allow.*`。設定與觸發見 [GitLab](gitlab/README.md)。

### 讀取

- `checkout`：寫 `CONTEXT.md`：標題、描述、觸發者 @bot 的留言
    - MR 另把 repo 放到 agent 資料夾
    - MR 另把 `uran-sinks` 對新增與修改的行的[掃描結果](code-analysis.md#自動掃描)寫入 `SINKS.md`；結果的 `static_scan` 有位置，沒有掃描時為原因 (`gitlab.static_scan`)
    - MR 改到 lockfile 時，結果的 `packages` 是[套件檢查](packages.md) (`sca.enabled`)
    - 描述只在建立者是觸發者或信任的使用者時寫入
    - Issue 的 internal note 不寫入，只寫略過的則數；觸發的 thread 是 internal 時保留那個 thread (`fetch_discussion` 相同)
    - 開關：`review_mr` 或 `process_issue`
- `fetch_discussion`：觸發者沒有 @bot 的留言、信任的使用者的留言 (含 @bot 的，只當參考) 寫入 `DISCUSSION.md`
    - 可另把不可信的內容逐則標示，寫入 `CONTEXT-untrusted.md`
    - 開關：同上
- `read_threads`：任務的討論串：是否 bot 開的、是否已解決；機密 Issue 與 Issue 的 internal note 讀不到
    - 一頁放不下的 thread 只回前面的留言，標示略過的則數
    - 開關：同上
- `mr_versions`：MR 的版本、兩次 push 之間的差異；GitLab 比對逾時時 `truncated` 為 `true` 並附 `note`
    - 開關：`review_mr`
- `read_reports`：MR 的 pipeline：狀態、coverage、CI 設定錯誤 (`yaml_errors`)、失敗的 job、失敗的測試，與 job 的 log
    - 指定 MR：`id` (claim 的任務)，或 `project` 與 `iid` (範圍內任一 MR，不需 claim)
    - `pipeline`：選用，這個 MR 較舊的或 child pipeline；省略為最新的
    - `failed_jobs`：id、名稱、stage、原因，最多 20 個；前 3 個 (不含允許失敗的) 附最後 40 行 log
    - `jobs: true`：改列所有 job 與狀態 (含同一個 commit 的 child pipeline，最多 10 個)，與這個 MR 最近 20 個 pipeline
    - `job`：選用，只讀這個 job 最後 300 行 log (約 20 KiB)，執行中的也可以
        - `line`：選用，改從這一行往後讀；以 `next_line` 續讀到 `null`，就是整份 log
    - 哪些 job 的 log 可以讀依 [`gitlab.read`](gitlab/configuration.md)；不能讀的在清單標 `log: false`，讀取時說明是哪個設定
    - log 去掉終端機控制碼與 Runner 的時間戳記；bot 讀不到 job 或 log 時寫在 `jobs_note`，讀不到測試報告時寫在 `tests_note`，其他照常回傳
    - `failed_jobs` 不含 child pipeline 的 job；pipeline 在 fork 執行時只有狀態、coverage 與 `yaml_errors`
    - 開關：`review_mr`
- `read_images`：範圍內任一 MR、Issue 描述與公開留言中的圖片，不需 claim
    - `kind` (`mr`、`issue`)、`project`、`iid`，與 `images`：文字標記中的編號，一次 1 到 10 個
    - 每張回傳 `file`：唯讀的 `/uploads/…`，以 Read 開啟；不能讀的回傳 `error` 說明原因，其他張照常
    - 誰貼的可以讀依 [`gitlab.read.images`](gitlab/configuration.md)，預設信任的人。同一張圖有信任的人也貼過就可以讀
    - 只讀上傳到這個專案的 PNG、JPEG、WebP、GIF；一張最大 10 MiB，一次合計 20 MiB。外部網址不下載
    - 檔案一天後刪除，合計最多 200 MiB，滿了先刪最舊的
    - 需要 GitLab 17.4 以上，bot 要是專案成員 (Guest 以上)。上傳檔案存在物件儲存時，要由 GitLab 代為下載 (`proxy_download`)
    - 開關：`kind` 為 `mr` 時 `review_mr`；為 `issue` 時 `review_mr` 或 `process_issue`
- `read_mr`：任一 MR 的描述、檔案清單、討論 (每則留言附 `discussion_id`)、diff
    - 開關：`review_mr`
    - 核准：範圍外的 MR 依 `gitlab.read_mr_out_of_scope`
        - 預設每個 MR、每個任務核准一次
- `read_issue`：範圍內 Issue 的標題、label、描述與公開留言
    - 機密 Issue 與 internal note 不回傳
    - 開關：`review_mr` 或 `process_issue`
- `search_code`：搜尋範圍內專案的程式碼，最多 50 筆
    - 開關：`review_mr` 或 `process_issue`
- `gitlab_list`：清單，`kind` 以外的參數依 kind，不屬於該 kind 的拒絕
    - `kind: projects`：範圍內、未封存的專案 (範圍只有一個群組時列該群組中 bot 看得到的，否則 bot 是成員的)
        - 開關：`review_mr` 或 `process_issue`
    - `kind: mrs`、`issues`：MR、Issue 清單，不列機密 Issue
        - 開關：對應的 `review_mr`、`process_issue`
        - `mrs` 可跨專案：以 `group` (群組路徑，含子群組) 取代 `project`，或只帶 `reviewer`、`author` 查整個範圍
            - `project`、`group`、`reviewer`、`author` 至少一個；`project` 與 `group` 不可同時使用
            - 每筆另有專案路徑 `path` 與 HEAD 的 `sha`；由新到舊 (建立時間)
            - `filtered_out`：這頁因範圍或 `gitlab.exclude` 濾掉的筆數，不含名稱與標題；帶 `search`、`labels` 時為 `null`
            - `truncated`：已到第 50 頁，後面可能還有，請縮小條件
            - 翻頁途中有 MR 合併、關閉或新增時，後面的會移位；要完整清單就從第 1 頁重讀
    - `kind: branches`：分支與是否受保護
        - 開關：`review_mr` 或 `process_issue`
    - `kind: labels`：專案 (含上層群組) 的 label 與說明，可用 `search` 篩選
        - 開關：`review_mr` 或 `process_issue`
    - `kind: pipelines`：pipeline 清單
        - 開關：`review_mr` 或 `process_issue`

### repo 與 push

這幾個 tool 也用於 GitHub，專案寫成 `github:<owner>/<repo>`。設定鍵換成 `github.*`；公開 repo 的 `push`、`create_mr` 預設每次都要核准。差異見 [GitHub](github/README.md#能力與核准)。

- `clone`：把範圍內專案的預設分支放到 agent 資料夾
    - 同一個專案已有 repo 時不重 clone，回傳既有的路徑 (`git fetch origin` 更新)
    - 不帶任務時建立 agent 持有的任務，只能 push、開 MR
    - 一併取得同一個 GitLab、範圍內的 submodule；範圍外與不合規則的列在 `skipped_submodules`，見 [agent 的 repo](gitlab/configuration.md#agent-的-repo)
    - 權限：`clone`
- `fetch_repo`：從 GitLab 更新登記的 repo 的 mirror (`origin`)，不動工作目錄與分支
    - 容器內的 `git fetch`、`git pull` 經 `git-remote-uran` 先呼叫它，再讀 mirror (物件經 alternates 借用)；更新失敗時警告並讀目前的 mirror
    - 不建立任務；只在 `clone` 為允許時可用 (詢問時不可：`link_repo` 登記的路徑可能還沒有內容，更新會整個 clone 下來，不能略過核准；容器內的 `git fetch` 這時只讀目前的 mirror)
- `link_repo`：把自己建立的 repo 登記到範圍內的專案
    - Thread 內用 Thread 的任務 (同一個專案，或還沒有專案的自訂任務，登記後綁上)，其他建立 repo 任務
    - 開關：`push`
- `push`：推登記的 repo 的分支，分支規則見 [push 的分支](gitlab/README.md#push-的分支)
    - 不帶 `id` 時用自己 claim 中同一個專案的任務，沒有時建立 repo 任務 (結果回傳 id)
    - 容器內的 `git push` 經 `git-remote-uran` 轉成這個 tool，規則相同
    - 新分支與 uran 建立的分支直接推；別人建立的既有分支依 `gitlab.push_foreign` (預設核准，只限 fast-forward)；預設分支一律拒絕
    - 含 key 形狀的內容拒絕；含已設定的秘密時依 [`gitlab.push_secrets`](gitlab/configuration.md)，預設等使用者核准
        - 錯誤列出每處的位置 (最終差異或 commit、檔案:行，commit 訊息與作者，或分支名稱) 與類別 (已設定的秘密或 key 形狀，如 `glpat-`)，最多 20 處；在 merge commit 時提示改用 rebase
        - [`gitlab.push_merge_own_only`](gitlab/configuration.md) 的專案不掃 merge 進來、已在 GitLab 上的內容
        - 不說是哪一個秘密；管理者在 WebUI 通知與稽核 (`push_secret`) 看得到名稱
        - [`gitlab.push_key_shapes`](gitlab/configuration.md) 為 `notify` 時，只有 key 形狀照常推送：結果的 `key_shapes` 列出位置，WebUI 通知與稽核 (`push_key_shape`)
        - 等核准或照常推送時，結果的 `secret_places` 列出含已設定秘密的位置，同樣不說是哪一個
    - 核准後的絕對上限：5000 個 commit、500 MB
    - 遠端分支已是同一個 commit 時不推送，回報 `up_to_date`
    - 任何一個 commit 把 Git LFS 管理的檔案 (`.gitattributes` 的 `filter=lfs`) 改成不是 LFS pointer 的內容時拒絕 (之後改回 pointer 也一樣)：uran 不上傳 LFS 物件
    - 成功後更新 mirror 與 repo 的 `origin/<分支>`：`git fetch origin` 拿得到剛推的分支
    - 結果與等核准時的 `static_scan`：[自動掃描](code-analysis.md#自動掃描)列出的位置 (`places`)、略過的檔案 (`files_skipped`)，或沒有掃描的原因 (`error`)。只是提醒，不影響推送
    - 改到 lockfile 時另有 `packages`：[套件檢查](packages.md)的結果，欄位同 [`scan_packages`](#套件檢查)；授權設成 `ask` 時可能要核准
    - 權限：`push`
    - 核准：改到 CI 設定，`push_ci` 為允許時免；比對的基準依 [`gitlab.push_ci_merge_base`](gitlab/configuration.md)，摘要會寫出
        - 有掃不到秘密的 commit (宣告 UTF-8 以外的 `encoding`，或 header 讀不懂)：每次，`auto` 也要，主對話不能代核准；核准綁定 commit 與這份清單。改寫成 UTF-8 就不需要
        - 含已設定的秘密 (`gitlab.push_secrets = "ask"`)：每次，`auto` 也要，主對話不能代核准；核准綁定 commit 與列出的位置
        - 空專案的第一次 push，`auto` 也要
        - 超過 50 個 commit 或 50 MB
        - force push，依 `gitlab.force_push`
        - 別人的既有分支 (含別人開的 MR 的來源分支)：`gitlab.push_foreign = ask` 時每次
        - 核准綁定 commit，只推核准時的 commit
- `create_mr`：從這個任務 push 過的分支開 MR (GitHub 為 PR)
    - 省略 `description` 時由 core 以分支的 commit 組成：只有一個 commit 時為它的內文 (去掉最後的 trailer)，多個時列出標題 (最多 50 個)。清洗與核准同自己寫的；核准後又 push 了新的 commit 使描述改變時，要重新核准
    - 標題最多 255 個字元 (GitLab 的上限)，清洗後超過時拒絕
    - 標題中不允許的 mention、跨專案引用的符號與開頭的 `/指令` 換成全形，見 [`gitlab.comment_filters`](gitlab/configuration.md)
    - 合併用 [`merge_mr`](#留言與審查)
    - push 的專案要仍在範圍內 (`push`、`mr_update` 也是)，不只任務的專案
    - 核准的摘要列出專案、來源與目標分支、標題、描述；描述放不下時寫明只顯示多少，核准前可看全文
    - 核准綁定專案：核准後把同名的分支推到別的專案時要重新核准
    - 權限：`create_mr`、`push`

GitLab 的 CI 設定指 `.gitlab-ci.yml`、`*.gitlab-ci.yml`、`*.gitlab-ci.yaml`、`.gitlab/`、專案自訂的設定檔與被 `include` 的 YAML。

### 留言與審查

- **給你看的理由**：`comment`、`comment_on`、`review`、`issue_update`、`mr_update`、`label_on` 可帶 `why` (為什麼，1–500 字元、一行) 與 `refs` (依據的檔案、commit、MR、Issue，規則同 [`confirm_later`](#追認))。只在[送出前的審核](web/reviews.md)顯示，不送到 GitLab，也不算在核准綁定的內容
- `comment`：回在觸發的 thread、新的 thread 或程式碼行上
    - `discussion_id` (`read_threads`、`read_mr` 給的)：回在指定的 thread，不能和 `file`、`line`、`new_thread` 一起用；`comment_on` 也可以
        - 回覆和 thread 一樣公開：thread 是公開的而留言要 internal 時拒絕並說明，不改發新的留言。留言存成 draft 時不擋
        - 要核准時先檢查能不能回，不能的不請你核准；核准綁定 thread，摘要寫出 thread 的 id
    - 程式碼行可帶審查時的 commit (`sha`，40 字元)：MR 之後有新 push 時，留言放在該版本的 diff
    - 不是這個 MR 的版本時拒絕
    - 清洗後以 bot 身分發出，預設 internal note
    - 含秘密的拒絕
    - `gitlab.mr.comment_draft` 開啟時，MR 上的留言存成 bot 的 draft note，由你在 WebUI 送出或刪除
    - 開關：`comment`
    - 核准：`comment` 為詢問時每則；摘要列出 `檔案:行` 與整則內容；放不下時寫明只顯示多少，你核准前可看全文，內容和送出的完全相同 (`request_changes`、公開的 `reviewed` 也是)
- `propose_reply`：提出回覆 (markdown，≤ 64 KiB)，你審查後才發出，agent 不能自己發出
    - 你可以先編輯；核准後 daemon 以核准的內容清洗、加前後綴，回在觸發的 thread
    - 一律直接發出，`gitlab.mr.comment_draft` 開啟也不是 draft
    - agent 以 `approval_status` 得知結果：`used` 已發出、`denied` 拒絕或不能發出
    - 發出前再查一次目前的設定：專案移出範圍、關閉類型、移除觸發者時不發出，改為 `denied`
    - 確定沒送到 GitLab (oberon 未連線、未初始化、限流、連不上 GitLab) 時稍後重試
    - 逾時或 GitLab 可能已套用時不重試，改為 `denied` (可能已貼出，先看討論串再重新提出)
    - 同時最多 3 則等待審查 (預設，見[請求與核准](#請求與核准))
    - 含秘密或 key 形狀的拒絕；你在審查時編輯過的內容含 key 形狀時，由你確認後可送出
    - 開關：`comment`
    - 核准：每則
- `comment_on`：對範圍內任一 MR、Issue 留言，不需 claim (WebUI 的對話與 Thread 沒有 claim 的任務，用它留言)；`comment`、`review` 找不到自己 claim 的任務時，錯誤訊息指向 `comment_on`
    - MR 可留在程式碼行上：同 `comment` 的 `file`、`line`、`side`、`sha`
    - 核准綁定行的位置，摘要列出 `檔案:行`
    - 開關：`comment` 與對應的 `review_mr`、`process_issue`
    - 預設[先審核](web/reviews.md) (`gitlab.mr.comments`、`gitlab.issue.comments`)；不審核時依 `gitlab.comment_any`，預設每則核准
        - 摘要放不下的留言同 `comment`，核准前可看全文
    - 存成 draft note 時通知你 (沒有任務會列出它)
- `review`
    - `request_changes`：留言要求修改，並撤回 bot 先前的 approve (撤回失敗時結果附 `warning`)
        - 開關：`comment`
    - `reviewed`：把 bot 的 reviewer 狀態設為 Reviewed
        - 沒有可送的說明時留下固定的「審查完成」；[`gitlab.mr.reviewed_note`](gitlab/configuration.md) 關閉時不留言
        - 開關：`comment`
    - `gitlab.mr.comment_draft` 開啟時只送固定通知；還有 draft note 時拒絕 (先由你送出或刪除)
    - 這時只送出自己那一則，不設 Reviewed 狀態
    - `approve`、`unapprove` MR：不接受 `body` (不會貼出)，說明以 `comment` 留言
        - 開關：`approve`，預設詢問
        - 核准：每次，`gitlab.approval.approve = auto` 時免
            - 核准綁定當時的 MR commit，有新 push 就要重新核准
    - `comment`、`comment_on`、`request_changes`、公開的 `reviewed` 與 `create_mr` 的描述加上 [`gitlab.comment_prefix`、`comment_suffix`](gitlab/configuration.md)
- `resolve_thread`：解決或重新開啟 bot 自己開的 thread
    - 核准的摘要寫出 thread 的 id
    - 開關：`comment`
    - 核准：`comment` 為詢問時每次
- `issue_update`：加或移除既有的 label、關閉或重新開啟 Issue
    - label 依 `gitlab.label_any`，同 `label_on`；關閉與重新開啟不經審核
    - 開關：`issue_update`
- `label_on`：加或移除範圍內任一 MR、Issue 的 label，不需 claim，一次合計 1..=20
    - 只能加專案 (含上層群組) 已有的 label，不存在時拒絕，不會自動建立
    - 機密 Issue 拒絕
    - GitLab 沒有照做時 (例如 bot 權限不足) 回錯誤，列出沒加上、沒移除的 label
    - 開關：MR 為 `mr_update` 與 `review_mr`，Issue 為 `issue_update` 與 `process_issue`；為拒絕時不能改
    - 依 `gitlab.label_any`，預設[先審核](web/reviews.md)；沒有地方可以審核時每次核准，核准綁定 MR 或 Issue 與 label
        - 請求核准之前先查 label 是否存在；名稱太長、摘要列不完時拒絕，請分次改
- `run_pipeline`：重跑範圍內任一 MR 的 pipeline，或觸發新的，不需 claim
    - `action`：`retry` 重跑最新 pipeline 中失敗與取消的 job，`new` 觸發新的 pipeline
    - 不執行手動 job，也不能只選一個 job：GitLab 重跑單一 job 時，會執行失敗過的手動 job
    - 拒絕並說明原因：MR 不是開啟中、來自 fork、來源分支受保護 (job 拿得到 protected variables)、最新的 pipeline 還沒結束
    - 開關：`pipeline` 與 `review_mr`
    - 核准：`pipeline` 為詢問時每次，預設詢問；MR 作者不是觸發者、信任的使用者或 bot 時，設為允許也要核准
        - 核准綁定 MR、動作、commit 與最新的 pipeline；之後有新的 commit 或 pipeline 就要重新申請
    - 立即回傳 pipeline 的 id 與狀態，不等結果
- `merge_mr`：`{project, iid, sha, squash}` 合併範圍內的 MR，不需 claim
    - `sha`：Agent 看過的 commit (`read_mr` 給的)；MR 目前的 commit 不同時拒絕，並回報目前的是哪一個
    - GitLab 的 `detailed_merge_status` 不是 `mergeable` 時拒絕並說明原因 (pipeline 失敗、有未解決的討論、需要核准等)，不請求核准
    - `squash` 省略時照 MR 的設定；是否刪除來源分支一律照 MR 的設定
    - 開關：`merge` 與 `review_mr`
    - 核准：每次，`gitlab.approval.merge = auto` 時免
        - 核准綁定 commit、目標分支與 squash，其中一項變了就要重新核准
        - 摘要列出分支、commit、pipeline 結果、未解決的討論數、核准數與標題；放不下時拒絕，請你自己合併
        - 主對話預設不能代核准 ([`approves`](configuration.md#agents名稱) 的 `mr_merge`)
    - 不能用於 GitHub 的 PR
- `mr_update`：設定 MR 的 reviewer，一次合計 ≤ 10
    - `mr`：這個任務開的 MR 的編號，省略時為 MR 任務本身；任務在不同專案開了相同編號的 MR 時要加 `project` (id 或路徑)
    - 只能指定 MR 的觸發者、信任的使用者與 bot
    - GitLab 沒有照做時 (例如 GitLab Free 只能有一位) 回錯誤，說明現在是誰
    - 指定 bot 等於請另一個 agent 審查，套用任務鏈上限
    - 開關：`mr_update`，預設詢問
- `request_related_mrs`：一併處理範圍內其他開啟中的 MR
    - 一次最多 `gitlab.mr.max_related` 個，預設 5
    - 別的 agent 持有的 MR 回報持有者；指定給別的 agent 的回報是誰，不接手
    - 由你指定的 MR 延伸的，新的任務同樣算你指定的 (沒有觸發者)
    - 直接接手時，沒開[任務佇列](tasks.md#任務佇列)的 Agent 不能接已在佇列、未指派的任務
    - 直接接手時，已在佇列而不受信任的任務要改用 `claim_task` 請求核准
    - 每接手一個都以當下的設定重新判斷：處理途中任務被轉移、取消，或設定收緊而不再允許時停止，其餘的 MR 標為 `failed`
    - 開關：`review_mr`；`claim` 權限為拒絕時只能接手指派給自己的 MR 任務 (同 `claim_task`)
    - 核准：有 MR 不能直接接手時
        - `gitlab.approval` 設為 `auto` 也要

## 請求與核准

### 查詢與提出設定

- `uran_info`：唯讀的現況，Agent 用來回答 uran 的問題與排除故障
    - uran 版本、是否要再執行 `uran start`、各服務是否執行中
    - 自己的模型、permission mode 與工作模式
    - 自己 Environment 的網域、套件白名單、轉送的 port，與 [secret](cli/agents.md#uran-env-secret) 的名稱與說明 (不含值)、[機密檔案](cli/agents.md#uran-env-secret-file)的路徑與說明；暫停的標 `paused`
    - 可以用 `propose_setting` 提出、且與預設值不同的設定；含秘密的值與監督 Agent 的設定不列
    - 處理過不受信任任務的 session：不列設定
- `propose_setting`：`{key, value, reason}` 提出一項設定變更，你核准後由 uran 寫入
    - [`propose_setting = false`](configuration.md#agents名稱) 的 Agent 不列出
    - `key`：WebUI [可直接改的設定鍵](web/README.md#設定)，或 `network` (在自己的 Environment 允許一個網域)
    - `value`：取代整個值，清單也是；`null` 恢復預設
    - 核准：每次都由你決定，不能設成通知，主對話也不能代核准；摘要有舊值、新值與原因，放寬的標示 `LOOSENS`，變更後會停止處理 GitLab 任務的標示 `WARNING`
    - 拒絕的設定
        - 監督 Agent 的：`agent.telemetry`、`agent.audit_source`、`agent.decoys`、`agent.decoy_locations`
        - `permissions.*`、秘密、其他 Agent 與 Environment
        - 只能在終端機改的，例如 `workspace`、`gitlab.url`、`web.port`
    - 拒絕的值：舊值或新值超過 500 字元 (你看不到全部)、含看不見的字元
    - 拒絕的網域：萬用字元、`<主機>:<port>`、IP、本機與區域網路的名稱、你暫停的網域 (含暫停的萬用項目涵蓋的)；其他規則同 `uran network allow`
    - 網域加進全域或 Environment 自己的清單，依 `domains_mode`；Environment 等待這個核准時不能刪除或改網域模式
    - 請求要來自自己的 Environment；處理過不受信任任務的 session 拒絕
    - 核准後設定已被改過 (舊值、放寬與否或網域模式不同) 時不套用，改為 `denied`；改 `engine` 而舊引擎還有 uran 的容器時也一樣
    - 稽核 `settings_changed`；要 `uran start` 才生效的設定，結果會說明

### 請求

每個 agent 同時最多 20 筆等待中的核准 (所有 tool 合計，各 agent 分開計算)，超過時拒絕，等你決定或過期後再請求；同一種操作 (留言、回覆、提問、每種 GitLab 操作；不含 push、接任務與套件等) 另外最多 3 筆。兩個上限可由你依 Agent 調整 ([`pending_approvals`、`pending_per_action`](configuration.md#agents名稱))，Agent 不能自己改。相同的請求沿用同一筆，不另外計。

- `request_approval`：請你同意或不同意一件事，≤ 1000 字元
    - 核准不執行任何操作
    - 每個 agent 最多 3 個等待中 (預設)
    - `task_id` 要是自己 claim 中的任務；Thread 的任務只有那段 Thread 能用
    - 核准：每次
- `approval_status`：查核准的結果：`approved`、`denied`、`expired` 等
    - `request_approval` 24 小時內沒有回覆為 `expired`
- `wait_approval`：等一個核准有結果，最多 10 分鐘，回傳同 `approval_status`
    - 只能等自己的核准
    - 不會自動重試，`approved` 後自己帶 `approval_id` 重試 (uran 自己套用的除外)
- `request_package`：申請 Environment 白名單外的套件，一次一個，不可含 `*`
    - pip 對被拒的套件只顯示 `No matching distribution found`，uran 在輸出後附上 Portia 的原因與這個 tool 的用法
    - Environment 的 `package_requests = deny` 時拒絕
    - Environment 依送出請求的容器 (來源 IP) 決定：設定的，或 agent 執行中的 session 開始時的
    - Agent 移到別的 Environment 後，舊容器裡的 session 仍申請原本的 Environment
    - 來自其他 Environment 的容器時拒絕；來源不是 Environment 的固定 IP 時用設定的
    - 核准：每次，核准就加入白名單
    - 核准後加進當時的範圍 (全域或 Environment 自己的清單)；等待期間改了 `packages_mode` 時不套用，改為 `denied`，要重新申請
- `request_learn_mode`：`{minutes, reason}` 申請開始[套件學習模式](cli/policy.md#學習模式)，用在要裝的套件太多、不適合逐一申請時
    - [`request_learn_mode = false`](configuration.md#agents名稱) 的 Agent 不列出
    - `minutes`：1 到 60，核准時起算
    - 期間所有 Environment 的 Agent 都能安裝任何套件；結束後由你勾選哪些加入白名單
    - 核准：每次都由你決定，不能設成通知，主對話也不能代核准
    - 已在學習中時不建立核准，直接回覆剩下幾分鐘
    - 拒絕：Environment 的 `package_requests = deny`、處理過不受信任任務的 session、上一次學到的套件還沒審查
    - 申請後才有一次學習待審查時，核准會放回等待中，你審查完再核准
- `request_component`：申請[環境元件](architecture.md#環境元件)，一次一個：`component` 為 `node`、`python`、`rust`、`dotnet`、`playwright`，`version` 為一到三段數字
    - 已經有的直接回覆 `installed`；在設定裡但還沒裝好時回覆 `installing`，裝不了時回覆 `failed` 與原因
    - `package_requests = deny`、或已有 12 個時拒絕；Environment 的決定同 `request_package`
    - 核准：每次；核准後在背景安裝，完成後同一個 session 可直接使用
    - 官方 image 建立未滿 3 天、沒有這個版本或下載失敗時，核准改為 `denied`，Environment 頁顯示原因
- `request_forward`：把 Environment 容器內的 port 永久轉送到主機 `127.0.0.1:<port>`
    - [`permissions.forward`](configuration.md#權限模式) 為 `deny` 時直接拒絕，不請你核准
    - `name` (選用)：改以 [`https://<name>.localhost:<web.dev_port>`](architecture.md#https-轉送) 開啟；名稱已被使用時拒絕，不建立核准
    - port 1024..=65535，WebUI 的 `web.port` 拒絕
    - 別的 Environment 已轉送、與 `db.forward` 相同、或 Environment 的永久轉送已滿時拒絕，不建立核准；已滿時列出佔用的 port
    - Environment 的決定同 `request_package`
    - 轉送的頁面在你的瀏覽器執行，不受 egress 白名單限制
    - 核准：每次，核准就寫進 [`forwards`](configuration.md#environments名稱)

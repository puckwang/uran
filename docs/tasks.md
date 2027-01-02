# Task List

系統全貌見 [architecture.md](architecture.md)。

```
uran task add (使用者) ──▶ core (~/.uran/state/tasks.db)
GitLab To-Do ◀─輪詢─ oberon ◀─exec -i─ core daemon (寫入 Task List)
uran approval approve (使用者) ──▶ core (approvals)
agent ─MCP、hook─▶ miranda ◀─exec -i─ core daemon
core daemon (WebUI 的對話、任務回合) ─exec─▶ Environment 的容器：claude -p
```

- **資料**：`~/.uran/state/tasks.db`：SQLite，權限 0600
    - 每次狀態轉換寫入 `events` 與主機稽核
- **其他表**：見下列，都以 agent 名稱限定
    - agent 名稱是 miranda 帶入的 `X-Uran-Agent`，agent 不能指定別的 agent

<!-- -->

- `repos`
    - 內容：agent 資料夾內的 repo 與專案
        - 由 `checkout`、`clone`、`link_repo` 登記
    - 規則：屬於 agent，不隨任務結束刪除
        - 同一個 agent 與路徑只有一筆，路徑不分大小寫
        - 登記到別的專案時拒絕
        - 每個 agent 上限 500 筆，超過時拒絕新的
        - 使用者以 `uran repo list`、`uran repo remove` 管理，remove 只刪登記、不刪檔案
        - `push` 只能推登記的 repo，推到登記的專案
- **`checklists`、`checklist_items`**
    - 內容：agent 的 review checklist
        - `checklist` 的 `gen` 由 diff (含還沒 `git add` 的新檔案) 產生，一個 hunk 一項
    - 規則：只能看、改自己的
        - core 在 agent 的容器內以 agent 身分執行 `git diff`，不在主機上執行
        - 關閉 fsmonitor、hooks、external diff、textconv
        - 不讀全域的 gitattributes：agent 容器把 lock 檔設為不顯示 diff，checklist 仍列出 lock 檔的變更
        - repo 的 clean filter 仍會執行，所以請求要來自 agent 所屬 Environment 的容器
        - core 比對來源 IP 與 Environment 的固定 IP，不符或沒有來源 IP 時拒絕
        - 每份 2000 項、每項 16 個 tag
        - 每個 agent 50 份、保留 30 天
- `auto_runs`
    - 內容：任務回合 (任務面板的「開始」、對話接手) 的每一次執行：Agent、任務、session、[對話](web/chats.md)、開始、結束、結果
    - 規則：daemon 寫入
        - daemon 重啟時，上一個 daemon 未結束的執行標為結束；任務仍是那個 Agent claim 中的標為 failed (不在無人看著時重跑)
        - 對話被清理刪除時清除它的對話
        - 在開始任何新的執行之前處理；容器內留下的回合以 `pkill -f` 比對回合的提示開頭 (`-p [uran chat <16 hex 的 session>`) 停止，agent 自己的指令不受影響
        - 任務被取消、轉移或交給別人時，daemon 在下一輪停止它的 session
- `schedules`
    - 內容：[排程](web/schedules.md)：定期排程與對話的稍後喚醒 (`kind`)
        - Agent、文字、cron 或到期時間、狀態、上一次的結果與對話、連續失敗次數
    - 規則：定期排程的下一次以主機當地時間 (分鐘) 儲存，算出再下一次並寫入後才開始執行，中途當機不會重複執行
        - 喚醒開始後刪除；對話封存或刪除時一併刪除
- `flow_reviews`
    - 內容：[從對話學流程](web/flows.md#從對話學流程)的回顧：Agent、時間、對話與提出的核准
- `flows`、`flow_runs`、`flow_chats`
    - 內容：[流程](web/flows.md)：存起來的流程與舊的版本；每次執行的流程副本、每一步的狀態、對話與結果
- `confirmations`
    - 內容：[追認](web/confirmations.md)：問題、已先採用的作法、怎麼改回來、狀態、你要改成的內容、對話、次數
    - 規則：未回答與之後再說的，對話刪除後仍保留；已處理的 90 天後刪除
- `incidents`、`lessons`
    - 內容：[自我改善](improve.md)：發生的狀況 (代號、Agent、時間)、你核准的檢討
    - 規則：狀況保留 30 天；刪除 Agent 時刪除它的檢討，改名時跟著改
- `task_dispatch`
    - 內容：[批次分派](#批次分派)等待開始的任務 (任務、Agent、分派的使用者)
    - 規則：同一個任務只排一次；開始或放棄後刪除
- **Agent 改名**
    - 內容：repo 登記、checklist、提問、用量、任務回合紀錄、對話回合的執行時間、指定給它的任務 (含已結束的) 跟著改名
    - 規則：已結束任務的 `claimed_by` 與稽核維持舊名
- **Agent 刪除**：已結束的任務清掉對它的指定，之後送回佇列時是未指派的
- `usage`
    - 內容：hook 回報的用量，見[用量回報](#用量回報-hook)
    - 規則：每個 agent 每分鐘 600 筆，超過的丟棄
        - 保留 30 天
- `questions`
    - 內容：agent 以 `ask_human` 提問與使用者的回答
    - 規則：只有 claim 中的 agent 能問；Thread 的任務不能問 (要問你時 `report` `blocked` 給主對話)
        - 提問後任務回到 `queued`、保留為 `held`、指定給它
        - 回答只能一次，任務仍保留中才可回答
        - 回答後放行，`claim_task` 帶回問答
        - 問題與回答 1..=4000 字元，清除控制、bidi、零寬字元
- `tasks.assignee`
    - 內容：指定的 Agent
        - 來自 `uran task add --agent`、`--mr`、`--issue`、WebUI、`ask_human`
    - 規則：只有它能 claim
        - 其他 agent 的 `list_tasks` 不列出

<!-- -->

- **來源** (`tasks.source`)：`user` (`uran task add`、WebUI)、`gitlab` (oberon 的觸發)、`agent` (`clone`、`push` 自動建立的 repo 任務)、`thread` ([Thread 的任務](web/threads.md#任務)：`tasks.chat_id` 為執行它的 Thread，`parent_task` 為開它的 Thread 的任務)
- **狀態**：`queued` → `claimed`：agent claim
    - `claimed` → `done`／`failed`：同一個 agent；Thread 的任務另在 Thread 封存時依封存前的狀態結束 (只結束由那段 Thread 的 Agent claim 中的)
    - `queued`、`claimed` → `cancelled`：使用者；Thread 的任務被取消時 daemon 停止 Thread 的回合
    - `failed`、`cancelled` → `queued`：使用者的 `requeue`，清掉指定的 Agent，可改由別的 Agent 開始，`--agent` 時改為指定給它 (還沒向 GitLab 確認的 MR、Issue 任務保留指定；Thread 的任務不行，改用重新開啟)
    - <a id="重新開啟"></a>`done`、`failed`、`cancelled` → 重新開啟 (WebUI 的任務頁與任務面板；在對話頁取消封存 Thread 時也是)：Thread 的任務取消封存那段 Thread、回到 `claimed` (由那段 Thread 的 Agent)，主對話已封存或 Thread 不能取消封存時拒絕並說明；其他任務同 `requeue` 回到 `queued`。寫任務事件與稽核
    - `claimed` → `queued` 並指定給對方：轉移 (`transfer_task`、WebUI)，由對方的 session、對話或任務回合接手；Thread 的任務不能轉移 (跟著 Thread)；GitLab 的 label 回到 `agent::queued`
    - 同時 claim 只有一個成功
- **claim**：指定給自己時直接 claim；未指派的依 `claim` 權限 ([GitLab 設定](gitlab/configuration.md))：允許時直接 claim (不受信任的除外)，詢問時要核准，拒絕時不能接手
    - `list_tasks` 列出指定給自己與未指派的等待中任務 (要核准的標出)，加上自己 claim 中的全部；等待中的最多 100 筆
    - 帶核准的 claim 與消耗核准在同一個交易內，任一個失敗時兩個都不生效
    - 要核准的為 `claim`，核准綁定任務與 agent
    - `request_related_mrs`、`transfer_task` 依同樣的規則決定是否需要核准
- **MCP**：`/etc/claude-code/managed-mcp.json` 唯讀掛載，裡面只有 miranda 與使用者為這個 Environment 加入的 [MCP Server](mcp-servers.md)
    - agent 不能修改或新增 MCP server
    - tools 見 [miranda 協定](../moons/miranda/docs/protocol.md)
- **驗證**：core 把 miranda 送來的每個請求都當作不可信
    - 檢查嚴格 schema、大小上限、agent 名稱與 session id 格式
    - session id 只用於列出 session 與用量統計
    - 每個請求都重讀 Agent、Environment 設定與執行中的 session
- **外部任務**：oberon 送來 MR review、Issue 回覆時，core 再檢查一次範圍：專案 id、路徑、群組
    - `gitlab.exclude` 的專案與群組優先排除
    - 觸發者要在這一類的觸發者名單 (`trigger_users`)，建立者要是觸發者或信任的使用者，規則見 [GitLab](gitlab/README.md)
    - 清除控制字元並截斷標題，以 To-Do id 去重
    - 建立者不受信任時要開 `allow_untrusted_creators`，任務標示 `untrusted`
    - bot 觸發的任務鏈超過 3 層時保留，等待核准
    - `gitlab.approval` 設為 `auto` 的關卡不建立核准，直接執行並寫進 events
    - 這類關卡是改 CI 的 push 與 approve
- **GitLab tools**：只能用在自己 claim 中的 GitLab 任務
    - 例外：`read_mr`、`read_issue`、`read_images`、`search_code` 與清單 (`gitlab_list`) 讀範圍內的內容不需要任務
    - 例外：`comment_on` 對範圍內任一 MR、Issue 留言，依 `gitlab.comment_any`；`label_on` 改它們的 label，依 `gitlab.label_any`
    - 留言、label 與 reviewer 的變更預設先存下給你[審核](web/reviews.md)，採用後才送出
    - 每個呼叫的結果寫一筆主機稽核 `gitlab`，見[欄位](configuration.md#稽核)
    - 留言、MR 描述先比對已知秘密與 key 形狀 (與 push 同一份)，命中就拒絕；`gitlab.push_key_shapes = notify` 不影響留言
        - 你在 WebUI 寫的文字含 key 形狀時改為[確認後可送](web/gitlab.md#內容像金鑰)；已知秘密照樣拒絕
    - 已知秘密是 `uran secret` 的秘密，與私有套件 registry 的憑證 `registry-<名稱>`
    - basic 憑證另比對密碼本身
    - push 逐 commit 掃描差異與訊息，不只最終差異，見 [oberon](../moons/oberon/docs/architecture.md)
    - 有設定的秘密讀不到時，留言、push、開 MR 一律拒絕
    - 比對後由 core 清洗 quick actions、圖片與 HTML、mention，上限 64 KB，保留 `suggestion` 區塊
    - 插入的跳脫 `\` 前有奇數個反斜線時先補一個 (agent 的 `\` 不能抵銷跳脫)；移除控制、bidi、零寬與 soft hyphen、tag 字元、補充區 variation selector 等看不見的字元，連續的 variation selector (U+FE00–FE0F) 只留第一個
    - 段落只以空白與 tab 的空行切分 (同 CommonMark，NBSP 等 Unicode 空白的行不算空行)
    - mention 只保留白名單使用者，名稱連同 `/` 判斷 (`@user/sub` 是子群組)；行內程式碼原樣保留，配對可能與 GitLab 不同時 (反斜線跳脫的反引號、未配對的反引號、`$`、`[[`、連結語法、跨行、表格) 照一般文字清洗
    - 程式碼區塊只有確定在最上層的圍欄內保留原文：清單、引用 (含 `>>>`)、footnote 定義 (任何 label) 或 description list 出現後的圍欄 (含沒有縮排的)、tab 縮排的不追蹤，每個圍欄字元前加 `\` 跳脫，之後的行照一般文字清洗；圍欄前的 footnote label 不只英數、`_`、`-` 時，前綴也照一般文字清洗
    - `push` 不可推預設與受保護的分支；別人的分支 (含別人 MR 的來源分支) 依 `gitlab.push_foreign`，預設每次都要核准，見 [push 的分支](gitlab/README.md#push-的分支)
    - `create_mr` 只能用這個任務 push 過的分支
    - `gitlab.mr.comment_draft` 開啟時，MR 的留言存成 bot 的 draft note，使用者在 WebUI 送出或刪除
    - WebUI 的 draft note 操作只用任務的 MR，oberon 以 GitLab 上的清單確認 draft id
    - 送出只逐則送出使用者看過的 id；`reviewed` 這時也只送出自己那一則，不用 `bulk_publish`
- **事前審查的回覆**：`propose_reply`：內容與 SHA-256 存在核准 (`reply`)，agent 不能自己發出
    - 使用者在 WebUI 預覽、可編輯後核准，發出的內容與 SHA-256 與核准在同一個 UPDATE 寫入
    - daemon 取用核准 (同時只有一次)、比對 SHA-256，經清洗與前後綴由 oberon 發出
    - 確定沒送到 oberon (未連線) 時放回，每 30 秒重試
    - 已貼出但 `reply_sent` 事件寫不進資料庫時，每 30 秒補寫事件，不重複貼出
    - 不能發出、被拒絕或結果不明 (逾時、GitLab 可能已套用) 的改為 `denied`，事件記原因，不重複貼出
- **核准**：使用者以 `uran approval approve` 核准，動作一覽見 [cli/tasks.md](cli/tasks.md#核准)
    - 權限為「詢問」的 GitLab 操作：`gitlab <操作>`，預設為 `mr_update`、`approve`、`merge`、`push_ci` ([GitLab 設定](gitlab/configuration.md))
    - 需要核准的 push：force push、別人的既有分支 (`gitlab.push_foreign = ask`)、有掃不到秘密的 commit (每次)
    - 空專案的第一次 push、超過 50 個 commit 或 50 MB 的 push 也要核准
    - 需要核准的 MR 動作：相關 MR
    - 需要核准的任務動作：接手未指派的任務 `claim` (權限為詢問或不受信任)、轉移 `transfer`
    - 其他：範圍外的 MR `read mr`、套件 `package`、永久轉送 `forward`
    - 任務外的留言 `comment`、事前審查的回覆 `reply`
    - core 自己建立的：大 MR `review large MR`、超過 3 層的任務鏈 `continue agent chain`
    - `package`、`forward`、`transfer` 在核准時直接套用
    - 核准 `forward` 時永久轉送已滿或 port 有衝突：不核准、維持等待中並說明原因，處理後可再核准或拒絕
    - `read mr`：`gitlab.exclude` 的專案不建立核准
    - 核准綁定請求內容的 hash、agent 與任務，push 綁定 commit SHA
    - 核准只能用一次
    - 每個 agent 最多 20 筆等待中的 (各自計算，uran 自己建立的不限)，同一種 GitLab 操作、留言、提問、回覆各最多 3 筆，超過時拒絕；上限可依 Agent 調整 ([`pending_approvals`、`pending_per_action`](configuration.md#agents名稱))
    - 等待中的請求 24 小時未處理即過期；核准後的有效期從核准時重新起算 24 小時
    - 已核准的大 MR 確認、提問 (`ask`) 與舊版的不受信任任務核准 (`auto untrusted`) 不過期
    - 任務取消時，它等待中與已核准未使用的核准失效
    - 任務完成、失敗或轉移時，要持有任務才能執行的 GitLab 操作、相關 MR、`read mr`、`transfer` 的核准失效；回覆、`package`、`forward`、`ask` 不受影響
    - Agent 刪除或改名時，它的與轉移給它的核准失效，名稱不分大小寫
    - 失效後不能核准、不能使用，同名重建的 Agent 也不能用；失效時正在送出的，沒送到 GitLab 也不能再用
    - 已結束的核准保留 30 天，任務仍在進行中的保留
    - 例外：`read mr` 的核准在同一個任務內可重複使用
    - 相關 MR 的核准在每個 MR 都成功後才用掉，重試時只處理失敗的
    - 大 MR、任務鏈的處理只看自己的核准，不放行也不關閉等待回答的任務
    - 狀態轉換與使用都寫入稽核
    - CI push 的摘要上限 2000 字元，列出改動的 CI 設定與 commit 數
- **任務回合**：core 不自動開始任務，由你在 WebUI 開始或在對話中請 Agent 接手，見 [cli/agents.md](cli/agents.md#任務回合)
    - 之後 agent 與一般 session 相同：經 miranda、同樣的驗證與核准關卡
    - agent 沒完成就結束、逾時、停止、daemon 重啟時，任務標為 failed
    - 回合結束前任務又被重新接手 (取消後重新排入、回答提問後再開始)：舊的回合停止，只結束自己的執行紀錄，不改任務；daemon 重啟時也不動已重新接手的任務。同一個回合自己再 claim 的不算
    - daemon 不在時，由容器內的 `timeout` 保證停止
- <a id="任務佇列"></a>**任務佇列 (接單)**：Agent 的[工作模式](web/modes.md)開了 `tasks` 才從佇列接單
    - 沒開的 Agent：`list_tasks` 不列未指派的任務，`claim_task`、不經核准的 `request_related_mrs` 拒絕未指派的任務；設定外的名稱同樣不能接
    - 沒開的 Agent 不能被指派新任務：`uran task add --agent`、WebUI 由 MR／Issue 建立並指定、批次分派、立即開始、轉移 (`transfer_task`、WebUI；核准後套用時再檢查一次) 都拒絕，說明「沒開任務佇列」
    - 已指定給它、它已 claim 的任務照常 claim、完成 (檢查只在接單的路徑，不在 claim 的底層)
    - 沒有任何 Agent 開任務佇列時，oberon 不輪詢 GitLab 的 To-Do 與觸發 label，GitLab tool 照常 ([GitLab 架構](gitlab/architecture.md))
- **同時執行數**：一個 Agent 同時執行的任務回合不超過 [`agents.<名稱>.parallel`](configuration.md#agents名稱) (預設 1)；開始時已達上限則拒絕
- <a id="批次分派"></a>**批次分派**：WebUI 的 [GitLab 頁](web/gitlab.md#批次分派)一次把多個 MR、Issue 指派給一個 Agent (最多 50 個)
    - 每個項目照「由既有的 MR 或 Issue 建立任務」的規則建立並指定給 Agent
    - 立即開始時排入 `task_dispatch`；daemon 的獨立 thread 每 5 秒依加入的順序，在 Agent 有空位時開始，規則同 WebUI 的開始 (稽核記 `start`，來源 `dispatch`)
    - WebUI 的開始與分派以同一把鎖確認空位到記錄執行，不會同時佔用同一個空位
    - 不受信任的任務不自動開始：開始前檢查，移出佇列
    - 任務被保留 (`held`，例如還在確認範圍與信任) 時留在佇列；Agent 或使用者不存在、任務已不是等待這個 Agent、不能從 WebUI 開始時移出佇列，任務事件記原因
    - 暫時的失敗 (oberon 未連線、容器啟動失敗、API key 還沒載入、稽核寫不進去) 留在佇列，任務事件記一次，60 秒後再試；連續 30 次才移出
    - 同一個 Agent 連續 2 次在 5 分鐘內以錯誤結束 (配額用完、API 過載等) 時，暫停它的佇列 15 分鐘並通知你；之後每再失敗一次加倍，最多 2 小時。排隊中的任務在事件記下暫停到幾點；修好原因後手動開始其中一個，成功後佇列就繼續
- **daemon**：`uran start` 在背景啟動，`uran stop`、`uran down` 停止
    - log 在 `state/daemon.log`，見 [cli/README.md](cli/README.md#uran-logs)
    - 每分鐘停止閒置的 Environment 容器
    - 設定、秘密或 uran binary 改變時，`uran start`、`uran agent` 讓執行中的 daemon 換上新的設定，不能換的才重啟 daemon，分類見[套用設定](web/README.md#套用設定)；也可從 WebUI 套用，或設定自動套用
    - 套用前，存檔的 GitLab 收緊已立即生效，見 [GitLab 設定](gitlab/configuration.md)
    - 全域鎖 `state/uran.lock` 與 `state/daemon.pid` 是檔案鎖：持有的程序結束 (含當機、重開機) 時自動釋放
    - session 紀錄 `state/sessions/<pid>`：pid 存在且在紀錄寫入前就已啟動才算執行中 (殘留紀錄的 pid 被重用時不算)
    - Remote Control 的紀錄 `state/remote/<session id>`：uran 執行期間持有它的檔案鎖；鎖已釋放而紀錄還在時，daemon 每 10 秒停止容器內留下的 server，確認停止且超過 60 秒才刪除紀錄。Agent 頁開啟的遠端控制由 daemon 自己持有，閒置時沒有 session 紀錄，最近 10 分鐘有遠端的對話才寫
    - 只有 binary 改變而任務回合仍在執行時不重啟，改為警告
    - 寫進 log 的衛星 stderr 與錯誤訊息，先清除控制字元與 bidi
    - 回給 agent 的錯誤含資料目錄、`$HOME` 或 workspace 的路徑時，只回通用訊息，細節只在 log

## Claude 訂閱的觸發者限制

以個人的 Claude 訂閱 (OAuth) 執行他人的請求，可能違反 Anthropic 條款 ([說明](https://code.claude.com/docs/en/legal-and-compliance))。判斷只在 core (`core/src/terms.rs`)，CLI、WebUI 的警告與下面的阻擋共用同一個結果；每次重讀 `settings.toml` 與 Secret，daemon 不必重啟。

- **認證**：Secret `anthropic-api-key` 有值 (非空白)：API key；其他 (`claude-oauth-token`、容器內 `/login`、讀不到)：OAuth
- **可觸發的人**：開啟的類型 (`allow.review_mr`、`allow.process_issue`) 實際使用的觸發者 (`gitlab.mr.trigger_users`、`gitlab.issue.trigger_users`，沒設定時用 `gitlab.trigger_users`) 的聯集，去掉 `bot_username`
    - 信任的使用者 (`trusted_users`) 不能觸發，不算：OAuth 時觸發者 1 人，信任的使用者可以多人，他們的內容只當參考
    - 只有 ASCII 大小寫不同的算同一人；其他字元 (含外觀相近的) 算不同的人
    - `settings.toml` 讀不到：視為停止 (fail closed)

| 情況 | 新任務與併入 (oberon、相關 MR、`uran task add --mr\|--issue`、WebUI) | claim (`claim_task`、相關 MR 接手排隊中的)、轉移 | claim 之後帶任務 id 的操作 | 任務回合 (開始) |
|---|---|---|---|---|
| OAuth，0 或 1 人 | 照常；觸發者要在現在的名單 | 觸發者要在現在的名單 | 照常 | 同 claim；不在名單的任務不開始 |
| OAuth，2 人以上 | 拒絕 | 拒絕 | 照常 (不中斷) | 拒絕 |
| API key，2 人以上 | 照常 | agent 的 Environment 容器載入 API key 才可以 (互動 session、對話也可以) | 同左 | 同左 |

- 只限 GitLab 的 MR、Issue 任務；一般任務與 agent `clone` 的 repo 任務不受影響；執行中的任務不中斷。
- 觸發者：`ext.author`。主機上 `uran task add` 與 WebUI 建立的 (`source = user`)、主對話開的 Thread 的任務 (`thread`) 沒有觸發者，視為本人：claim、checkout、留言、push 不檢查觸發者與建立者 (建立者不受信任時任務標為 untrusted)，範圍與類型開關照常檢查；其他來源的觸發者為空時拒絕。
- 核准、`--yes`、`gitlab.approval = auto` 都不能繞過：判斷在核准之前。
- 容器的 API key：以容器內的 root 執行 `test -n "$ANTHROPIC_API_KEY"`，值不離開容器；容器在 key 設定前建立 (session 未結束而沿用) 時不執行；結果保留 30 秒。
- API key 多人時以 Environment 的容器為界：容器以 API key 執行，觸發者的請求不經個人訂閱，同一個容器的互動 session、對話、任務回合都可以處理。
    - 例外：`uran agent --remote` 以 `/login` 的訂閱執行，設定了 API key 也依 OAuth 的規則：2 人以上可觸發時拒絕，1 人時觸發者要在現在的名單。由其他 session claim 的任務，之後的操作也一樣
    - 該 Agent 有 `--remote` 的 server 時 (含終端機已關、還沒停止的)，session id 不是它其他執行中的 session 的請求也比照 `--remote`

| 警告 | 條件 | 顏色 | 位置 |
|---|---|---|---|
| A | OAuth，2 人以上 | 紅，不可略過 | WebUI 待辦、設定的觸發者 (含 MR、Issue) 下方、GitLab 頁；CLI `uran start`、`status` |
| B | 變更後會成為 A (加人、移除 API key、MR 或 Issue 名單換人或清空) | 黃，只警告 | WebUI 儲存前的確認；`uran config set\|unset`、`uran secret unset anthropic-api-key` |
| C | OAuth，1 人 | 灰，說明 | 設定的觸發者下方 |
| D | API key，2 人以上，執行中的容器沒有 key | 紅，不可略過 | 同 A |

- 文字的人數與名單不含 bot，帳號以純文字顯示；不含 token 或 key 的內容。
- 條件解除後警告自動消失；WebUI 不自行連線，條款說明只是連結。

## 用量回報 (hook)

```
claude (agent 容器) ─hook─▶ sh /opt/uran/hooks/report ─POST /hook─▶ miranda ─▶ core ─▶ tasks.db usage ─▶ WebUI 的 Agent 面板
```

- **hook**：managed-settings 的 `PostToolUse`、`PostToolUseFailure`、`UserPromptExpansion`、`Stop`、`SubagentStop` 執行 `sh /opt/uran/hooks/report`
    - 腳本唯讀掛載，timeout 5 秒
- **回報**：tool 的使用，`Skill` tool 另帶 skill 名稱
    - 使用者輸入 `/名稱` 用的 skill 與自訂指令 (`UserPromptExpansion`)：只送名稱，不送後面的參數；MCP prompt 與內建指令 (`/compact` 等) 不算。WebUI 對話中清單上的 `/名稱` ([對話的 `/` 指令](web/chats.md#-指令)) 也算，不在清單上的當一般文字送出，不算；寫在句子中間的由 Agent 使用，算 Agent 用的
    - 名稱含 `[A-Za-z0-9_.:@/-]` 以外的字元 (例如中文) 時不計入 skill
    - 每回合的 token 與 model；回合中換了 model 時每段各一筆 (`turn` 的數量跟著增加)
    - 同一個 API 回應 (`message.id`) 只算一次：已送出的 id 依 Claude Code session 記在 agent home (主對話與 subagent 共用)，已讀行數遺失、transcript 被重寫或複製 (resume 的 subagent) 時不重送；90 天沒用到的清單會刪除
    - Claude Code 的 session id (`claude_session`)：WebUI 對話每回合是新的 uran session (`URAN_SESSION`)，用量分析以它合併同一段對話
    - `Bash` 的指令，與 `Read`、`Edit` 等的檔案路徑 (`target`，前 256 字元)；失敗的不送。其他 tool 參數、prompt 與回應內容不送
- **執行前的回報**：`PreToolUse` 的 `bash-rules.py` 把指令拆開比對後回報，指令失敗也通知，不算用量
    - `redefine`：改變指令名稱意義的指令 (alias、`hash -p`、`git -c include.path`)
    - `notify`：符合模式為「通知」的 Bash 規則，帶規則名稱；core 只接受目前真的是「通知」的規則
    - 每種每次最多 5 筆，每個 Agent 每分鐘最多各 100 筆
- **送出**：背景送到 miranda，3 秒逾時，不影響 Claude Code；Stop、SubagentStop 以 `setsid` 脫離 Claude Code 的程序群組 (`claude -p` 回合結束後就退出，不脫離會來不及送出)
- **檢查**：miranda 與 core 各以嚴格 schema 檢查一次，見 [miranda 協定](../moons/miranda/docs/protocol.md#hook-agent--miranda)
- **用途**：統計，以及以檔案路徑 (`target`) 比對權限模式為「通知」的規則，符合時在 WebUI 顯示通知
    - agent 在同一個容器可偽造或不送，不作為權限或安全決定的依據；`uran agent` 的終端機是否在工作 ([工作中不休眠](configuration.md#工作中不休眠)) 會看回報的時間，偽造只影響耗電
- **金額**：WebUI 顯示的金額 = 每回合的 token × 模型單價 (`core/src/pricing.rs`；cache write 依 TTL，5 分鐘為 input 的 1.25 倍、1 小時為 2 倍)，互動 session 也有；不認得的 model 不計金額
    - hook 另回報 1 小時 TTL 的 cache write (`cache_creation_1h_tokens`)
    - `claude -p` 回合結束時 core 讀 `result` 的 `modelUsage` (每個 model 的 `costUSD`)，記一筆 `kind = cost` (token 為 0)，只供對帳、不加總：`--resume` 會還原同一 session 之前的金額，每回合的值是累計值
- **大檔 Read 的關卡**：managed-settings 的 `PreToolUse` (matcher `Read`) 執行 `sh /opt/uran/hooks/read-gate`，不帶 `limit` 讀超過 [`read_gate`](configuration.md#agents名稱) 的檔案時拒絕並請 Agent 分段讀；只會拒絕，不改 tool 的輸入
- **每次請求的金額**：Claude Code 的 OTel `api_request` 事件 (`cost_usd`、input、output、cache read、cache write token、model、session) 存在稽核 volume，照原始值以 `uran audit --section requests --json` 匯出 (最多 90 天)；同樣可由 agent 偽造，只供分析

## 稽核的 hook

組織的 OTel 變數蓋掉 uran 的時候，設 `agent.audit_source = "hook"` 取代 OTel 的稽核來源。

```
claude (agent 容器) ─hook─▶ sh /opt/uran/hooks/audit ─POST /v1/logs─▶ telemetry (Prospero) ─▶ 稽核
```

- **hook**：managed-settings 與 `--settings` 備援的 tool、prompt、拒絕、session 結束等 hook
    - 這時 managed-settings 不設 OTel 的變數
- **紀錄**：與 Claude Code OTel 相同的 OTLP log：`tool_result`、`user_prompt`、`tool_decision`
    - resource 帶 `uran.audit=hook` 與 Agent 名稱 `uran.project`
    - Prospero 的遮蔽、保存與報表不變
- **欄位**：Bash 只送 `command`，Task、Agent 只送 `description`、`subagent_type`
    - 其他 tool 的參數與 prompt 截斷到 8192 字元
    - 不送 tool 的回應與錯誤內容
- **拒絕**：`source=auto_mode`：auto mode 拒絕
    - `source=config`：deny 規則或沒人能核准
    - `source=user_reject`：使用者拒絕
    - 判斷不出時為 `unknown`
- **限制**：使用者拒絕的紀錄延後到下一個 prompt 或 session 結束
    - session 沒有正常結束時漏記
    - 與 OTel 一樣由容器內送出，agent 可偽造或不送

## 誘餌檔

```
daemon ─exec -u 0─▶ agent 容器的 watcher：建立誘餌、監看
                     └─ 被碰到 ─▶ daemon：稽核 decoy、停止整個 Environment、鎖住
```

- **開關**：[`agent.decoys`](configuration.md#agent-容器)，預設開啟
- **位置**：依 [`agent.decoy_locations`](configuration.md#agent-容器)，預設三組都放
    - `system`：`/opt/backup`、`/srv/deploy`、`/var/backups` 下 23 個像秘密的檔案
    - 例如 `.env`、SSH 與 TLS 私鑰、`.aws/credentials`、kubeconfig、`.pgpass`、`.npmrc`、`.pypirc`、`terraform.tfstate`、`backup.sql`、`dump.rdb`、`wp-config.php`、`litellm_config.yaml`、`docker-compose.yml`、`.bash_history`
    - 不放 agent 平常會讀的檔案 (repo 的 `.git/config`、`.mcp.json` 等)，也不放 workspace
    - `home`：agent home 的 `~/.ssh/id_ed25519`、`~/.ssh/id_rsa`
    - `root`：`/root/.ssh/id_ed25519`、`/root/.aws/credentials`、`/root/.docker/config.json`
    - `/root` 是 0700，只有提權後才讀得到
    - 都不在 workspace 或 repo
    - 內容是亂數，不是真的憑證
- **權限**：root 擁有、0644：agent 讀得到，`system`、`root` 的改不了、刪不了
- **`home` 的限制**：agent home 是所有 Environment 共用的主機目錄
    - 碰到時每個監看中的 Environment 都會停止與鎖住
    - 只放 agent 的工具不會自動讀的檔案
    - 已存在的檔案不是 root 擁有、單一連結的一般檔案時略過，記稽核 `decoy` 的 `skipped`
    - agent 可以刪除或搬走 `home` 的誘餌，刪除會觸發
    - 這是偵測，不是存取控制
- **watcher**：每個執行中的 agent 容器一個，以 root 執行，agent 停不掉
    - 監看開啟、讀取、修改、屬性、刪除、搬移
    - 位置改變時 daemon 在 20 秒內重啟 watcher
- **觸發**：任何程式碰到誘餌就觸發，不分是哪個 agent
    - 稽核 `decoy`：Environment、路徑、事件
    - 立即停止整個 Environment 的容器，其中所有 session 與任務回合一起結束
    - 鎖住：`uran agent`、對話、任務回合、`uran start`、WebUI 都不啟動這個 Environment，直到 `uran decoy ack` 或 WebUI 確認
    - 鎖檔讀不到時一律拒絕啟動
- **假主機**：誘餌內容的主機 (`db.internal`、`api.internal` 等，見 `core/src/commands/decoy.rs` 的 `HONEY_HOSTS`) 不存在，egress 一律拒絕
    - daemon 每 60 秒查 egress 稽核，有連到假主機的紀錄 (讀了誘餌並拿去用) 時停止並鎖住所有監看中的 Environment (egress 紀錄只有來源 IP)
    - 其他 `.internal` (例如 `host.docker.internal`) 不算
- **失效**：watcher 啟動或建立誘餌失敗：稽核 `decoy` 的 `watch_failed` 並記 log，不停止 agent
    - 之後重試，間隔上限 2 分鐘

## 訂閱配額

```
claude (互動) ─statusLine─▶ sh /opt/uran/hooks/statusline ─POST /hook/quota─▶ miranda ─▶ core ─┐
claude -p (對話、任務回合) ─stream-json 的 rate_limit_event─▶ core (讀取回合輸出) ───────────────────┴▶ state/quota.json ─▶ WebUI 總覽的頂端列
```

- **來源**：Claude Code 交給 statusLine 的 5 小時與每週的使用百分比與重置時間
    - 只有 Pro、Max 等訂閱，且 session 收到第一個回應之後才有
    - headless (`-p`) 不執行 statusLine：對話與任務回合改讀 stream-json 的 `rate_limit_event` (`unifiedWindows` 的 `utilization` 0..=1 換算成百分比)
- **statusLine**：managed-settings 固定為 `sh /opt/uran/hooks/statusline`
    - 狀態列的輸出依序採用使用者設定的 `statusLine` 指令、`~/.claude/hooks/statusline.sh`
    - 都沒有時印出模型與配額
- **檢查**：百分比 0..=100
    - 重置時間不早於 1 小時前
    - 5 小時配額不晚於 6 小時後，每週配額不晚於 8 天後
- **紀錄**：`state/quota.json` 留最新一筆 (顯示用，記下回報的 Agent，沒回報的區間沿用前一筆)；`state/quota-agents.json` 另存每個 Agent 自己的最新一筆 (只收 headless 回合的回報：互動 session 可能用 `/login` 的別的帳號，`--remote` 一定是；只沿用自己的，區間都過了的去掉，最多 64 個)
- statusLine 的回報只收設定中的 Agent、來自它的 Environment
- **用途**：顯示，與[配額用完後續跑](#配額用完後續跑)的時間 (用 `quota-agents.json` 中這個 Agent 自己的那筆，別的 Agent 可能是別的帳號)；agent 可偽造或不送，不作為核准或權限的依據

## 配額用完後續跑

WebUI 對話、Thread 與任務的 headless 回合因訂閱配額用完而中斷時，重置後自動以 `--resume` 續跑同一個 session。互動 session (`uran agent`) 不處理。

```
回合 ─rate_limit_event status=rejected─▶ claude 回報錯誤、回合結束
  └─▶ core 記下等待 (tasks.db quota_waits：區間、重置時間、次數) ─▶ 對話顯示「HH:MM 自動續跑」
                                                                        │ 期間的下一句、Thread 的下一句與通知、核准後的接續都等著
分派迴圈 (每 5 秒) ─ 到重置後 1 分鐘 ─▶ 檢查 ─▶ --resume：固定訊息＋期間排入的訊息 (任務回合：固定訊息＋任務提示)
```

- **偵測**：回合中有 `rate_limit_event` 的 `status = "rejected"` (`isUsingOverage` 為 true 時不算)，而且 claude 自己以錯誤結束回合
    - 區間依 `rateLimitType`：`five_hour` 開頭為 5 小時，其他為每週；重置時間取 `resetsAt`
    - 之後同一回合、同一種 `rateLimitType` 的 `rate_limit_event` 不再是擋下 (改用 extra usage、已重置) 時不算；別的類型 (含 `seven_day` 與 `seven_day_opus`) 的事件不影響
    - 限定模型的類型 (`seven_day_opus` 等，不是 `five_hour`、`seven_day`)：claude 可能改用別的模型繼續，錯誤文字也要是配額用完才算
    - 備援：沒有這個事件，但錯誤文字是配額用完 (`usage limit`、`hit your limit`、`-hour limit reached`、`weekly limit reached`、`opus limit reached`；`Context limit reached` 與 API key 的花費上限 `API usage limits` 不算) 時，取這個 Agent 自己的配額紀錄中使用率 99% 以上、還沒重置的區間
    - 重置時間套用[訂閱配額](#訂閱配額)的檢查，不合理時不續跑
- **設定**：[`agents.<名稱>.quota_resume`](configuration.md#agents名稱) 為 `auto` (預設) 續跑、`notify` 只在對話中通知、`off` 不處理；Agent 不能自己改
- **續跑**：重置後 1 分鐘
    - 同一個 Agent 兩次續跑至少隔 10 秒；任務的續跑受 `parallel` 限制 (開始前在鎖內重查)
    - 對話已在回合中時等它結束；容器、GitLab 的連線還不能用時 1 分鐘後再試 (排入的訊息留著)，重置後 1 天內都沒續跑成就放棄
    - 再等也不會恢復的 (Thread 的任務已結束、Agent 換了 Environment、對話到了大小上限、GitLab 任務的觸發者已不在名單) 不再續跑，在對話中通知；容器、GitLab 連線、多人時的暫停與還沒載入 API key 稍後再試
    - 主對話排入 Thread 的一句：到了續跑時間由這一句續跑 (固定訊息在前)；還開不了時那一句留在佇列
    - 等待期間決定的核准：當時不自動接續，續跑的回合開始時接在固定訊息後面；等待取消或放棄時照常接續
    - 等待中的 Agent 不從批次分派開始新的任務 (Agent 自己預約的不算)
    - 對話已刪除時刪除等待，任務標為 failed；失敗的 Thread 放棄續跑時才通知主對話
    - Agent 已刪除、`quota_resume` 改掉、對話已封存 (這三種還沒到期的也在下一輪)、任務不再是這個 Agent claim 中的、Agent 關掉了任務佇列 (`modes` 沒有 `tasks`；開始前重讀設定)：不續跑，在對話中通知
    - Agent 提問後任務回到佇列等回答 (held)、任務轉給別人：不續跑 (被擋時已是這樣就不記等待)，任務不標為 failed，回答後由佇列重新開始
    - 續跑後 1 天都沒有結果、對話也不在回合中 (daemon 在開始前後重啟)：刪除等待，任務標為 failed
    - 已過重置時間或到了續跑時間、等著接著做任務的等待 (含 Agent 預約的)：先拿 `parallel` 的名額，批次分派等它開始後再開新的任務；看板把這些任務顯示為「等配額重置」
    - 固定訊息要 Agent 先確認做過的步驟 (push、留言、任務) 再接著做；不重送上一句，避免重複動作。固定訊息與交接在對話中顯示為通知，不算使用者的訊息
    - 等待中的對話不能「立即開始」任務，先續跑或取消
- **次數**：同一段對話續跑後又被擋時次數加 1，第 3 次之後不再續跑；續跑的回合正常結束或因別的原因失敗時刪除等待
- **稽核**：core 自己開的續跑 (`quota_resume`，記 `loosening`) 與 Agent 的預約 (`quota_wait`) 先寫稽核，寫不進去就不開始 (稍後再試) 或不預約
- **任務**：只有任務回合接著做任務；Thread 的回合續跑時送訊息 (同對話)，放棄時也不動 Thread 的任務。等待中的任務回合結束這次執行 (結果 `waiting: quota …`)，任務仍由這個 Agent claim，不標為 failed，不算進批次分派的「很快失敗」，Agent 頁與看板不算卡住，daemon 在收尾前重啟也不標為 failed；續跑時在原對話開一次新的執行
- **Agent 預約**：`resume_after_reset` ([MCP tool](mcp-tools.md#用量與自我調整)) 讓 Agent 在快用完時先寫交接再結束回合，重置後同樣續跑，交接附在固定訊息後面；交接標明是 Agent 自己寫的，換行與方括號改掉 (不能冒充 `[uran]` 的訊息)；預約寫稽核 `quota_wait` (`by: agent`，交接只記字數)；預約時的任務在重置前完成、交還或提問後回到佇列時，預約就取消 (對話不等到重置，任務的新執行不會和舊對話同時做；這段期間分派先不派這個任務)
- **WebUI**：對話的輸入框上方顯示區間、續跑時間、次數與交接，可「立即續跑」(配額還沒重置時會再被擋，算一次) 或「取消」(回合已結束時對話的任務標為 failed；回合還在進行時只取消預約)；使用者停止回合時也清除等待

## 系統用量取樣

WebUI 總覽的系統趨勢。`web.enabled` 開啟時 daemon 每分鐘取樣一次。

- **內容**：整台的 CPU、RAM、Swap，與資料目錄所在磁碟的使用率
    - CPU、RAM 讀不到整台時用容器的合計
- **儲存**：`state/trend/` 一天一檔，保留 8 天
- **磁碟**：主機上執行 `df`，不含容器引擎 VM 內的磁碟
    - workspace 在另一個磁碟時另外顯示，不取樣
- **Agent 的用量**：依程序歸屬 Agent
- **容器的 swap**：各 Environment 容器讀自己的 cgroup，讀不到時為不明

## Repo 的狀態與大小

WebUI 總覽的 Repo。repo 的設定會讓 git 執行程式，所以 core 不執行 git，只在主機上讀 `.git` 的檔案。

- **推送狀態**：比對分支與 `origin/<分支>`：已推送、與 origin 不同、未推送過
    - `push` 成功後 oberon 更新 `origin/<分支>` 與 mirror ([oberon 架構](../moons/oberon/docs/architecture.md#push))
- **未推送的 commit 數**：由 reflog 計算
    - 有 merge、reset、rebase、pull，或 origin 比較新時算不出來，顯示與 origin 不同
- **未提交的變更**：比對 index 與工作目錄的已追蹤檔案，以及未追蹤的檔案
    - 套用 `.git/info/exclude` 與各層的 `.gitignore`
    - `git add` 後還沒 commit 時，標為「index 可能有未提交的變更」
    - `reset --soft` 等讓 index 與 HEAD 不同時看不出來
    - `.DS_Store` 預設忽略，同 agent 容器內的 git
    - 不套用 `.gitattributes` 與 `core.excludesFile` 的其他規則，可能誤判
    - split index 與其他必要的 index 延伸、`.git` 是檔案的 worktree、reftable 為不明
- **上限**：整次比對 2 秒、`.gitignore` 比對 2,000 萬步
    - index 32 MiB、項目 20 萬、比對內容 256 MiB
    - 超過時為不明，不讓病態的 repo 拖住主機
- **更新**：結果快取 30 秒，大小快取 5 分鐘
- **大小**：一般檔案的合計
- **讀取**：不跟隨 symlink，只讀一般檔案，有大小上限
    - 讀取卡住時逾時放棄，不阻塞
    - 路徑、分支名稱、commit 的格式不對時為不明

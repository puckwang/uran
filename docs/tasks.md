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
- `todos`
    - 內容：agent 自己的待辦：`open`、`doing`、`done`
        - 可連到任務
    - 規則：只能改、刪自己的
        - 每個 agent 未完成的上限 200 筆
        - done 的只保留最近更新的 200 筆，其餘在新增時刪除
        - 單行，1..=500 字元，清除控制、bidi、零寬字元
- `guidance`
    - 內容：supervisor 給被監督 Agent 的建議
    - 規則：見 [Supervisor](#supervisor)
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
- `task_dispatch`
    - 內容：[批次分派](#批次分派)等待開始的任務 (任務、Agent、分派的使用者)
    - 規則：同一個任務只排一次；開始或放棄後刪除
- **Agent 改名**
    - 內容：repo 登記、todo、checklist、guidance、提問、用量、任務回合紀錄、指定給它的未結束任務跟著改名
    - 規則：已結束任務的 `claimed_by` 與稽核維持舊名
- `usage`
    - 內容：hook 回報的用量，見[用量回報](#用量回報-hook)
    - 規則：每個 agent 每分鐘 600 筆，超過的丟棄
        - 保留 30 天
- `questions`
    - 內容：agent 以 `ask_human` 提問與使用者的回答
    - 規則：只有 claim 中的 agent 能問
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

- **狀態**：`queued` → `claimed`：agent claim
    - `claimed` → `done`／`failed`：同一個 agent
    - `queued`、`claimed` → `cancelled`：使用者
    - `failed`、`cancelled` → `queued`：使用者的 `requeue`
    - `claimed` → `queued` 並指定給對方：轉移 (`transfer_task`、WebUI)，由對方的 session、對話或任務回合接手
    - 同時 claim 只有一個成功
- **claim**：指定給自己時直接 claim；未指派的依 `claim` 權限 ([GitLab 設定](gitlab/configuration.md))：允許時直接 claim (不受信任的除外)，詢問時要核准，拒絕時不能接手
    - `list_tasks` 列出指定給自己與未指派的等待中任務 (要核准的標出)，加上自己 claim 中的全部；等待中的最多 100 筆
    - 帶核准的 claim 與消耗核准在同一個交易內，任一個失敗時兩個都不生效
    - 要核准的為 `claim`，核准綁定任務與 agent
    - `request_related_mrs`、`transfer_task` 依同樣的規則決定是否需要核准
- **MCP**：`/etc/claude-code/managed-mcp.json` 唯讀掛載，裡面只有 miranda
    - agent 不能修改或新增 MCP server
    - tools 見 [miranda 協定](../moons/miranda/docs/protocol.md)
- **驗證**：core 把 miranda 送來的每個請求都當作不可信
    - 檢查嚴格 schema、大小上限、agent 名稱與 session id 格式
    - session id 只用於列出 session 與用量統計
    - 每個請求都重讀 Agent、Environment 設定與執行中的 session
- **外部任務**：oberon 送來 MR review、Issue 回覆時，core 再檢查一次範圍：專案 id、路徑、群組
    - `gitlab.exclude` 的專案與群組優先排除
    - 觸發者與建立者要在這一類的信任名單，規則見 [GitLab](gitlab/README.md)
    - 清除控制字元並截斷標題，以 To-Do id 去重
    - 建立者不受信任時要開 `allow_untrusted_creators`，任務標示 `untrusted`
    - bot 觸發的任務鏈超過 3 層時保留，等待核准
    - `gitlab.approval` 設為 `auto` 的關卡不建立核准，直接執行並寫進 events
    - 這類關卡是改 CI 的 push 與 approve
- **GitLab tools**：只能用在自己 claim 中的 GitLab 任務
    - 例外：`read_mr`、`read_issue`、`search_code` 與清單 (`gitlab_list`) 讀範圍內的內容不需要任務
    - 例外：`comment_on` 對範圍內任一 MR、Issue 留言，依 `gitlab.comment_any`，預設每則核准
    - 每個呼叫的結果寫一筆主機稽核 `gitlab`，見[欄位](configuration.md#稽核)
    - 留言、MR 描述先比對已知秘密與 key 形狀，命中就拒絕
    - 已知秘密是 `uran secret` 的秘密，與私有套件 registry 的憑證 `registry-<名稱>`
    - basic 憑證另比對密碼本身
    - push 逐 commit 掃描差異與訊息，不只最終差異，見 [oberon](../moons/oberon/docs/architecture.md)
    - 有設定的秘密讀不到時，留言、push、開 MR 一律拒絕
    - 比對後由 core 清洗 quick actions、圖片與 HTML、mention，上限 64 KB，保留 `suggestion` 區塊
    - 插入的跳脫 `\` 前有奇數個反斜線時先補一個 (agent 的 `\` 不能抵銷跳脫)；移除控制、bidi、零寬與 soft hyphen、tag 字元、補充區 variation selector 等看不見的字元，連續的 variation selector (U+FE00–FE0F) 只留第一個
    - 段落只以空白與 tab 的空行切分 (同 CommonMark，NBSP 等 Unicode 空白的行不算空行)
    - mention 只保留白名單使用者，名稱連同 `/` 判斷 (`@user/sub` 是子群組)；行內程式碼原樣保留，配對可能與 GitLab 不同時 (反斜線跳脫的反引號、未配對的反引號、`$`、`[[`、連結語法、跨行、表格) 照一般文字清洗
    - 程式碼區塊只有確定在最上層的圍欄內保留原文：清單、引用 (含 `>>>`)、footnote 定義 (任何 label) 或 description list 出現後的圍欄 (含沒有縮排的)、tab 縮排的不追蹤，每個圍欄字元前加 `\` 跳脫，之後的行照一般文字清洗；圍欄前的 footnote label 不只英數、`_`、`-` 時，前綴也照一般文字清洗
    - `push` 的分支要符合 `branch_prefix` 或 `extra_branch_prefixes` 任一個，或是別人開的 MR 的來源分支
    - 推到別人 MR 的來源分支時，每次都要核准
    - `create_mr` 只能用這個任務 push 過的分支
    - `gitlab.mr.comment_draft` 開啟時，MR 的留言存成 bot 的 draft note，使用者在 WebUI 送出或刪除
    - WebUI 的 draft note 操作只用任務的 MR，oberon 以 GitLab 上的清單確認 draft id
    - 送出只逐則送出使用者看過的 id；`reviewed` 這時也只送出自己那一則，不用 `bulk_publish`
- **事前審查的回覆**：`propose_reply`：內容與 SHA-256 存在核准 (`reply`)，agent 不能自己發出
    - 使用者在 WebUI 預覽、可編輯後核准，發出的內容與 SHA-256 與核准在同一個 UPDATE 寫入
    - daemon 取用核准 (同時只有一次)、比對 SHA-256，經清洗與前後綴由 oberon 發出
    - 確定沒送到 oberon (未連線) 時放回，每 30 秒重試
    - 不能發出、被拒絕或結果不明 (逾時、GitLab 可能已套用) 的改為 `denied`，事件記原因，不重複貼出
- **核准**：使用者以 `uran approval approve` 核准，動作一覽見 [cli/tasks.md](cli/tasks.md#核准)
    - 權限為「詢問」的 GitLab 操作：`gitlab <操作>`，預設為 `mr_update`、`approve`、`push_ci` ([GitLab 設定](gitlab/configuration.md))
    - 需要核准的 push：force push、別人的既有分支 (`gitlab.push_foreign = ask`)
    - 空專案的第一次 push、超過 50 個 commit 或 50 MB 的 push 也要核准
    - 需要核准的 MR 動作：相關 MR
    - 需要核准的任務動作：接手未指派的任務 `claim` (權限為詢問或不受信任)、轉移 `transfer`
    - 其他：範圍外的 MR `read mr`、套件 `package`、永久轉送 `forward`
    - 任務外的留言 `comment`、事前審查的回覆 `reply`
    - core 自己建立的：大 MR `review large MR`、超過 3 層的任務鏈 `continue agent chain`
    - `package`、`forward`、`transfer` 在核准時直接套用
    - `read mr`：`gitlab.exclude` 的專案不建立核准
    - 核准綁定請求內容的 hash、agent 與任務，push 綁定 commit SHA
    - 核准只能用一次
    - 等待中的請求 24 小時未處理即過期；核准後的有效期從核准時重新起算 24 小時
    - 已核准的大 MR 確認、提問 (`ask`) 與舊版的不受信任任務核准 (`auto untrusted`) 不過期
    - 任務取消時，它等待中與已核准未使用的核准失效
    - Agent 刪除或改名時，它的與轉移給它的核准失效，名稱不分大小寫
    - 失效後不能核准、不能使用，同名重建的 Agent 也不能用
    - 已結束的核准保留 30 天，任務仍在進行中的保留
    - 例外：`read mr` 的核准在同一個任務內可重複使用
    - 相關 MR 的核准在每個 MR 都成功後才用掉，重試時只處理失敗的
    - 大 MR、任務鏈的處理只看自己的核准，不放行等待回答的任務
    - 狀態轉換與使用都寫入稽核
    - CI push 的摘要上限 2000 字元，列出改動的 CI 設定與 commit 數
- **任務回合**：core 不自動開始任務，由你在 WebUI 開始或在對話中請 Agent 接手，見 [cli/agents.md](cli/agents.md#任務回合)
    - 之後 agent 與一般 session 相同：經 miranda、同樣的驗證與核准關卡
    - agent 沒完成就結束、逾時、停止、daemon 重啟時，任務標為 failed
    - daemon 不在時，由容器內的 `timeout` 保證停止
- **同時執行數**：一個 Agent 同時執行的任務回合不超過 [`agents.<名稱>.parallel`](configuration.md#agents名稱) (預設 1)；開始時已達上限則拒絕
- <a id="批次分派"></a>**批次分派**：WebUI 的 [GitLab 頁](web/gitlab.md#批次分派)一次把多個 MR、Issue 指派給一個 Agent (最多 50 個)
    - 每個項目照「由既有的 MR 或 Issue 建立任務」的規則建立並指定給 Agent
    - 立即開始時排入 `task_dispatch`；daemon 的獨立 thread 每 5 秒依加入的順序，在 Agent 有空位時開始，規則同 WebUI 的開始 (稽核記 `start`，來源 `dispatch`)
    - WebUI 的開始與分派以同一把鎖確認空位到記錄執行，不會同時佔用同一個空位
    - 不受信任的任務不自動開始：開始前檢查，移出佇列
    - 任務被保留 (`held`，例如還在確認範圍與信任) 時留在佇列；Agent 或使用者不存在、任務已不是等待這個 Agent、不能從 WebUI 開始時移出佇列，任務事件記原因
    - 暫時的失敗 (oberon 未連線、容器啟動失敗、API key 還沒載入) 留在佇列，任務事件記一次，60 秒後再試；連續 30 次才移出
- **daemon**：`uran start` 在背景啟動，`uran stop`、`uran down` 停止
    - log 在 `state/daemon.log`，見 [cli/README.md](cli/README.md#uran-logs)
    - 每分鐘停止閒置的 Environment 容器
    - GitLab 設定、秘密、workspace 位置、WebUI 設定、agent 容器的 compose 變數 (`agent.memory`、`cpus`、`git_user_*`、`apt_packages`、`lsp`、`npm_min_age_days`)、`db.enabled`、uran binary 改變時，`uran start`、`uran agent` 重啟 daemon
    - 重啟前，存檔的 GitLab 收緊已立即生效，見 [GitLab 設定](gitlab/configuration.md)
    - 全域鎖 `state/uran.lock` 與 `state/daemon.pid` 是檔案鎖：持有的程序結束 (含當機、重開機) 時自動釋放
    - session 紀錄 `state/sessions/<pid>`：pid 存在且在紀錄寫入前就已啟動才算執行中 (殘留紀錄的 pid 被重用時不算)
    - 只有 binary 改變而任務回合仍在執行時不重啟，改為警告
    - 寫進 log 的衛星 stderr 與錯誤訊息，先清除控制字元與 bidi
    - 回給 agent 的錯誤含資料目錄、`$HOME` 或 workspace 的路徑時，只回通用訊息，細節只在 log

## Claude 訂閱的觸發者限制

以個人的 Claude 訂閱 (OAuth) 執行他人的請求，可能違反 Anthropic 條款 ([說明](https://code.claude.com/docs/en/legal-and-compliance))。判斷只在 core (`core/src/terms.rs`)，CLI、WebUI 的警告與下面的阻擋共用同一個結果；每次重讀 `settings.toml` 與 Secret，daemon 不必重啟。

- **認證**：Secret `anthropic-api-key` 有值 (非空白)：API key；其他 (`claude-oauth-token`、容器內 `/login`、讀不到)：OAuth
- **可觸發的人**：開啟的類型 (`allow.review_mr`、`allow.process_issue`) 實際使用的名單 (`gitlab.mr.trusted_users`、`gitlab.issue.trusted_users`，沒設定時用 `gitlab.trusted_users`) 的聯集，去掉 `bot_username`
    - 只有 ASCII 大小寫不同的算同一人；其他字元 (含外觀相近的) 算不同的人
    - `settings.toml` 讀不到：視為停止 (fail closed)

| 情況 | 新任務與併入 (oberon、相關 MR、`uran task add --mr\|--issue`、WebUI) | claim (`claim_task`、相關 MR 接手排隊中的)、轉移 | claim 之後帶任務 id 的操作 | 任務回合 (開始) |
|---|---|---|---|---|
| OAuth，0 或 1 人 | 照常；觸發者要在現在的名單 | 觸發者要在現在的名單 | 照常 | 同 claim；不在名單的任務不開始 |
| OAuth，2 人以上 | 拒絕 | 拒絕 | 照常 (不中斷) | 拒絕 |
| API key，2 人以上 | 照常 | agent 的 Environment 容器載入 API key 才可以 (互動 session、對話也可以) | 同左 | 同左 |

- 只限 GitLab 的 MR、Issue 任務；一般任務與 agent `clone` 的 repo 任務不受影響；執行中的任務不中斷。
- 觸發者：`ext.author`。主機上 `uran task add` 與 WebUI 建立的 (`source = user`) 沒有觸發者，視為本人：claim、checkout、留言、push 不檢查觸發者與建立者 (建立者不受信任時任務標為 untrusted)，範圍與類型開關照常檢查；其他來源的觸發者為空時拒絕。
- 核准、`--yes`、`gitlab.approval = auto` 都不能繞過：判斷在核准之前。
- 容器的 API key：以容器內的 root 執行 `test -n "$ANTHROPIC_API_KEY"`，值不離開容器；容器在 key 設定前建立 (session 未結束而沿用) 時不執行；結果保留 30 秒。
- API key 多人時以 Environment 的容器為界：容器以 API key 執行，觸發者的請求不經個人訂閱，同一個容器的互動 session、對話、任務回合都可以處理。

| 警告 | 條件 | 顏色 | 位置 |
|---|---|---|---|
| A | OAuth，2 人以上 | 紅，不可略過 | WebUI 鈴鐺、設定的信任的使用者 (含 MR、Issue) 下方、GitLab 頁；CLI `uran start`、`status` |
| B | 變更後會成為 A (加人、移除 API key、MR 或 Issue 名單換人或清空) | 黃，只警告 | WebUI 儲存前的確認；`uran config set\|unset`、`uran secret unset anthropic-api-key` |
| C | OAuth，1 人 | 灰，說明 | 設定的信任的使用者下方 |
| D | API key，2 人以上，執行中的容器沒有 key | 紅，不可略過 | 同 A |

- 文字的人數與名單不含 bot，帳號以純文字顯示；不含 token 或 key 的內容。
- 條件解除後警告自動消失；WebUI 不自行連線，條款說明只是連結。

## 用量回報 (hook)

```
claude (agent 容器) ─hook─▶ sh /opt/uran/hooks/report ─POST /hook─▶ miranda ─▶ core ─▶ tasks.db usage ─▶ WebUI 的 Agent 面板
```

- **hook**：managed-settings 的 `PostToolUse`、`PostToolUseFailure`、`Stop`、`SubagentStop` 執行 `sh /opt/uran/hooks/report`
    - 腳本唯讀掛載，timeout 5 秒
- **回報**：tool 的使用，`Skill` tool 另帶 skill 名稱
    - 每回合的 token 與最後的 model
    - 同一個 API 回應 (`message.id`) 只算一次：已送出的 id 依 Claude Code session 記在 agent home (主對話與 subagent 共用)，已讀行數遺失、transcript 被重寫或複製 (resume 的 subagent) 時不重送
    - Claude Code 的 session id (`claude_session`)：WebUI 對話每回合是新的 uran session (`URAN_SESSION`)，用量分析以它合併同一段對話
    - 不送 tool 參數、prompt 或回應內容
- **送出**：背景送到 miranda，3 秒逾時，不影響 Claude Code；Stop、SubagentStop 以 `setsid` 脫離 Claude Code 的程序群組 (`claude -p` 回合結束後就退出，不脫離會來不及送出)
- **檢查**：miranda 與 core 各以嚴格 schema 檢查一次，見 [miranda 協定](../moons/miranda/docs/protocol.md#hook-agent--miranda)
- **用途**：只用於統計
    - agent 在同一個容器可偽造或不送，不作為任何決定的依據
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
- **假主機**：誘餌內容的主機 (`db.internal`、`api.internal` 等，見 `core/src/commands/decoy.rs` 的 `HONEY_HOSTS`) 不存在，egress 一律拒絕
    - daemon 每 60 秒查 egress 稽核，有連到假主機的紀錄 (讀了誘餌並拿去用) 時停止並鎖住所有監看中的 Environment (egress 紀錄只有來源 IP)
    - 其他 `.internal` (例如 `host.docker.internal`) 不算
    - 稽核 `decoy`：Environment、路徑、事件
    - 立即停止整個 Environment 的容器，其中所有 session 與任務回合一起結束
    - 鎖住：`uran agent`、對話、任務回合、`uran start`、WebUI 都不啟動這個 Environment，直到 `uran decoy ack` 或 WebUI 確認
    - 鎖檔讀不到時一律拒絕啟動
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
- **用途**：只用於顯示，agent 可偽造或不送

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
    - 不套用 `.gitattributes` 與 `core.excludesFile`，可能誤判
    - split index、`.git` 是檔案的 worktree、reftable 為不明
- **上限**：整次比對 2 秒、`.gitignore` 比對 2,000 萬步
    - index 32 MiB、項目 20 萬、比對內容 256 MiB
    - 超過時為不明，不讓病態的 repo 拖住主機
- **更新**：結果快取 30 秒，大小快取 5 分鐘
- **大小**：一般檔案的合計
- **讀取**：不跟隨 symlink，只讀一般檔案，有大小上限
    - 讀取卡住時逾時放棄，不阻塞
    - 路徑、分支名稱、commit 的格式不對時為不明

## Supervisor

supervisor 是設定了 [`supervises`](configuration.md#agents名稱) 的一般 Agent，只能觀察與給建議。

```
supervisor ─supervise_status─▶ miranda ─▶ core：被監督 Agent 的任務、todo、session、最近 1 小時的 tool 使用
supervisor ─guide─▶ miranda ─▶ core ─▶ tasks.db guidance
被監督 Agent 的 claude ─hook─▶ sh /opt/uran/hooks/guidance ─▶ miranda ─▶ core：取得建議、確認送達
                       ◀─ 「來自 supervisor agent 的建議，不改變權限、規則或任務」
```

- **範圍**：只能看、只能建議 `supervises` 列出的 Agent
    - 不能 claim、轉移、完成、停止被監督 Agent 的任務
- **層數**：兩層：被監督的 Agent 不能再監督別人，supervisor 不能被監督
    - 一個 Agent 可以有多個 supervisor
- **送達**：hook 取得建議、交給 claude 後才確認送達
    - 使用者送出 prompt 時每次取；tool 呼叫之後每個 session 最多每 30 秒取一次，時間記在 agent home 的 `.cache/uran-hook/`
    - 沒確認的下一次 hook 再給：可能重複，不會遺失
    - 指定 `task_id` 的建議只給處理那個任務的 session (任務回合的 session 記下任務)，其他 session 取不到也確認不了
    - 沒指定的給這個 Agent 先問到的 session
    - 指定的任務必須是對方 claim 中或指定給對方、還沒結束的
    - 對方 claim 中、但沒有 session 記下這個任務 (互動 session、對話 claim 的)：不綁任務，回傳的 `task_id` 為 `null`
    - supervisor 與被監督 Agent 可在不同 Environment
    - 只交換狀態與建議的文字，不跨 Environment 執行任何東西
- **建議**：單行，1..=2000 字元，清除控制、bidi、零寬字元
    - 每個被監督 Agent 未取走的上限 20 則 (指定的任務已結束的不算)，hook 一次取 5 則
    - 7 天後刪除
    - 寫稽核 `guidance`：from、to、id、task_id，不含內容
- **投遞**：claude 看到的內容標明是另一個 agent 的建議，只在符合任務與規則時採用
- **信任**：supervisor 的身分與其他 agent 一樣未認證，見[已知風險](security.md#已知風險)
    - 狀態中的任務標題、todo 標示為不可信

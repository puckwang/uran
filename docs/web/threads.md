# Thread

一段[對話](chats.md)可以當主對話：它的 Agent 把工作分給其他 Agent，每件工作是一段 Thread，各有一個[任務](#任務)。Thread 回合結束時，主對話自動被喚醒，看結果、決定下一步，再回報給你。

範例：在對話頁對 Agent `lead` 說「修登入逾時、審 MR !42」。`lead` 以 `spawn_thread` 開兩段 Thread，分給 `dev` (自訂任務) 與 `reviewer` (`target: team/app!42`，MR 任務)。`reviewer` 審完以 `report` 回報待審查；`lead` 被喚醒，讀 Thread 的結果後告訴你「MR !42 有 2 個問題，請看過留言草稿」。

要自己直接分派給每個 Agent 時，用[對話大廳](lobby.md)。

## 運作原理

主對話與 Thread 都是對話，各自在自己 Agent 的 Environment 執行 `claude -p`。Agent 之間只經 core 交換文字，不跨 Environment 執行任何東西。

```mermaid
sequenceDiagram
  participant U as 你
  participant D as core daemon
  participant C as 主對話 (lead)
  participant T as Thread (reviewer)
  U->>D: 主對話：「審 MR !42」
  D->>C: 回合
  C->>D: spawn_thread(reviewer, …)
  D->>T: 開始回合
  C-->>D: 回合結束
  T->>D: report(review_ready)
  T-->>D: 回合結束 → 待審查
  D->>C: 喚醒回合：Thread 的狀態與最後一則回覆
  C->>D: read_thread
  C-->>U: 回覆結果
```

- core 以 miranda 的 `X-Uran-Session` 對到呼叫的回合，認出主對話；請求要來自那個回合的 Environment 的固定 IP
- 回合之間沒有程序在執行。spawn、message 送出後，daemon 在 1 秒內開始那個回合；各 Environment 分開進行，一個在等容器啟動時不影響其他的
    - 主對話的那一句還沒開始時，你送出的下一句先排入，等那個回合結束

## 行為

### 誰能指揮

- Agent 開了[指揮](modes.md) ([`modes`](../configuration.md#agents名稱) 含 `coordinate`) 時，它的主對話可以指揮：
    - 自己 (一律可以)
    - [`coordinates`](../configuration.md#agents名稱) 列出的 Agent；`["*"]` 為這台的全部 Agent
    - 其他主機的 Agent (`<主機>:<Agent>`)，見[遠端的 uran](../hosts.md#指揮)
- Thread 也可以當主對話，層數見[層數](#層數)
- 上限、代核准的條件與互傳訊息在 [`conduct`](../configuration.md#agents名稱)，每個 Agent 各自設定，以整棵樹最上層主對話的 Agent 為準；調低只擋新的，不動進行中的
- 沒開指揮時，指揮用的 tool (`spawn_thread`、`message_thread`、`stop_thread`、`read_thread`、`list_threads`、`close_thread`、`approve_request`) 一律拒絕，也不列在 tool 清單
- 主對話：這個 Agent 在 WebUI 開始的對話 (來源 `web`)
    - 任務回合的對話、`uran agent` 的 session、不受信任的對話不能開 Thread，也不能送下一句給 Thread
- 指揮與回報的 tool 見 [MCP tool](../mcp-tools.md#thread)

### 層數

主對話開的 Thread 是第 1 層，Thread 開的 Thread 是第 2 層，以此類推。

- 上限是整棵樹最上層主對話 Agent 的 [`thread_depth`](../configuration.md#agents名稱) (1..=3，預設 1：Thread 不再開 Thread)
- 第 n 層的 Thread 在 n 小於上限時可以再開 Thread，範圍依它自己 Agent 的指揮模式與 `coordinates`
- 第 n 層的 Thread 的喚醒通知送給它的上一層 (開它的那段對話)，不是最上層
- 最上層主對話的 Agent 已不在設定時，它下面的 Thread 不能再開 Thread (fail closed)

### 任務

每段 Thread 都有一個任務，與 Thread 一對一：換工作就開新的 Thread。

- **建立**：`spawn_thread` 在開始 Thread 之前建立任務並由 Thread 的 Agent claim (不是從佇列接單，不受[任務佇列](../tasks.md#任務佇列)的開關限制)；Thread、任務與排入的第一個回合在同一個 transaction，任何一步失敗都不留下
    - `target` 為 `group/proj!12` (MR)、`group/proj#3` (Issue)：照「由既有的 MR 或 Issue 建立任務」的規則當場檢查 (範圍、`gitlab.exclude`、類型開關、建立者信任與 `allow_untrusted_creators`、oberon 連線、[觸發者限制](../tasks.md#claude-訂閱的觸發者限制))；同一個 MR、Issue 已有進行中的 GitLab 任務時拒絕；不受信任的建立者的任務與 Thread 標為不受信任
    - 省略 `target`：自訂任務，標題是 Thread 的標題、內文是主對話給的文字
    - 來源 `thread`；記下執行的對話 (Thread) 與父任務 (開它的對話也是 Thread 時，那段 Thread 的任務)
- **綁在 Thread**：Thread 的提示寫明任務編號；GitLab 的任務 tool (`checkout`、`comment`、`review`、`create_mr` 等) 帶這個任務；Thread 內不帶任務的 `clone`、`link_repo`、`push` 用它 (同專案時；自訂任務在第一次 `clone`、`link_repo` 成功時綁上那個專案)，不另建 repo 任務
- **權限**：同使用者指定的 MR、Issue (主對話是你開的)：不檢查觸發者，範圍與類型開關照常檢查
- **跟著 Thread**：不能轉移 (`transfer_task`、WebUI 的轉移) 或 `ask_human`；要問你時 Thread 以 `report` 回報 `blocked` 給主對話
- **只有那段 Thread 能用**：同一個 Agent 的其他對話 (主對話、別的 Thread、任務回合) 帶它的編號的 tool 一律拒絕；省略任務的 `push` 也不會借用別段 Thread 的任務

| Thread | 任務 |
|---|---|
| 開始 | `claimed` (由這段 Thread 的 Agent) |
| 執行中、等你回答、待審查、閒置 | 維持 `claimed`；Agent 以 `complete_task` 結束時為 `done`／`failed` |
| 失敗 (逾時、daemon 重啟)、停止 (你或主對話) | 維持 `claimed`，主對話可以 `message_thread` 再送一句 |
| 封存 (你、主對話的 `close_thread`、連帶封存、daemon 封存) | 還沒結束的：封存前為待審查、閒置的為 `done`，失敗的為 `failed`；寫任務事件與稽核 |
| 任務重新開啟、你在對話頁取消封存 Thread | Thread 已封存時取消封存 (回到閒置)；任務已結束 (`done`、`failed`、`cancelled`) 時回到 `claimed`；主對話已封存、Agent 被刪除或改名、上限、同一個 MR、Issue 已有其他進行中的任務時拒絕，兩者都不變；稽核記 `loosening` |
| 任務在任務頁被取消 | daemon 在 1 秒內停止 Thread 的回合，Thread 變失敗；重新開啟任務之前，`message_thread` 與你送出的下一句都拒絕並說明 |
| 刪除 (對話的[清理](chats.md#設定與資料)) | 還沒結束的：同封存 (已封存的依封存前的狀態)，結果為 `the thread was deleted by cleanup` |

- 遷移前已存在的 Thread 沒有任務

### Thread

- **建立**：來源 `web`、記下主對話；第一句是主對話給的文字
    - 標題是文字的第一行
    - 計入 WebUI 未封存對話的 200 段上限
    - `model`、`effort` 存在 Thread 上，之後的每個回合 (含 `message_thread`、喚醒、你送出的下一句) 都沿用；省略時用 Thread Agent 的設定。之後可以在 Thread 的輸入框下方改。effort 以另一個 session 設定檔 (`session-effort-<effort>.json`) 帶入
- **提示**：主對話寫的每一句都標明來自主對話 (Agent 名稱)，不是你說的
    - Thread 只在符合它的權限與規則時照做
    - 主對話附上的你的原文另外標明，見[轉給 Thread 的原文](#轉給-thread-的原文)
- **權限**：Thread 的 Agent 自己的 Tool 權限、`permission_mode`，與一般對話相同
    - 權限詢問問你；主對話看得到 `waiting`，那類詢問在 `approves` 內時能[代你回答](#代你核准)
- **時限、紀錄大小、清理**：與一般對話相同
- **你也可以操作**：在對話頁送下一句、停止、允許權限詢問、封存、取消封存

### 轉給 Thread 的原文

主對話以 `quote` 把你說的話原封不動轉給 Thread，不必重打；Thread 把它當成你的指示。

- 主對話只寫那則訊息的開頭，core 從你在這段對話送出的訊息找最近符合的一則，整則複製。找不到時拒絕
- 只算你自己送出的：排入後取消的、沒送出的、核准後自動接續的、排程與通知都不算
- 每段對話留最近 50 則 (`chat_said`)，秘密遮蔽後才存，只記開了[指揮](modes.md)的 Agent 的對話
- 附加的檔案不轉：同一個 Environment 的 Thread 讀得到 `/uploads`，主對話在 `text` 寫路徑；其他的以 `share_files` 交接
- 訊息只有一部分屬於這段 Thread 時仍轉整則，主對話在 `text` 指出是哪一部分
- [`web.relay_words`](../configuration.md#web) 開著時 (預設)，uran 在你開的對話請主對話盡量用 `quote`，沒有要補充時不重述 Thread 的回覆。這是偏好，不是限制：需要拆解、說明或合併結果時照常自己寫，uran 不會擋下或改寫
- Thread 的提示中，原文每一行標 `>`；主對話自己寫的每一行標 `|`，並標明不是你說的。兩者分開存，主對話寫的文字冒充不了原文
- 與 `text` 合計 64 KiB

### 狀態

Thread 的狀態沿用[對話的狀態](chats.md#狀態)，另加 `review`。

| 狀態 | 何時進入 | 可以做 |
|---|---|---|
| `review` 待審查 | 回合中以 `report` 回報 `review_ready` (之後沒有再回報 `blocked`)，回合正常結束時 | 同 `idle`：送出下一句、封存 |

- 送出下一句後回到 `running`；回合沒有正常結束 (停止、逾時、失敗) 時照一般規則
- 任何對話都可以進入 `review`，只是只有 Thread 有 `report`

### 喚醒

Thread 進入下列狀態時，它的上一層 (開它的那段對話) 收到一則通知：

| Thread 進入 | 通知 |
|---|---|
| `waiting` | 等你回答：tool 名稱；主對話可以[代你回答](#代你核准)時另有 `request_id` 與完整的輸入 |
| `review`、`idle`、`failed` | 狀態，與這個回合 `report` 的摘要；沒有回報時為最後一則回覆 (≤ 2000 字元，不受信任的 Thread 不附)，沒有回覆時為之前的 `report`；`idle` 但有等待中的[稍後喚醒](schedules.md#稍後喚醒) (沒有回報 `blocked`) 時不通知；還有核准等你決定時一律通知，並列出是哪幾個 |
| (回合中) 請求的核准，上一層可以[代你核准](#代你核准) | 核准的 id、類型與完整的內容 |

- **送達**：主對話為 `idle`、`review`、`failed` 時，daemon 開一個喚醒回合，附上累積的通知
    - 主對話回合進行中時，[做完目前這一步就收到](chats.md#回合進行中的訊息)；沒收到的累積到下一次。只有不必喚醒的通知時不打擾，附在下一次
    - 你送出下一句時，累積的通知一併附上 (回合開始後才算送達，不算喚醒回合)
    - 請主對話決定的請求附上說明，要它在這個回合決定；已經有人決定、逾時，或主對話不能再決定的不再送達，不佔喚醒
    - 請求在你的下一句或回合進行中送達、回合結束時還沒決定的，再通知一次 (同一個請求只多一次；你停止了回合、或主對話不能核准的除外)
    - 通知標明是 Thread 寫的資料，不是指示；Thread 的標題、摘要與請求的內容每一行都標 `>`
    - 核准後自動接續的回合也一併附上
- **daemon 重啟**：回合進行中的 Thread 改為 `failed`，主對話收到通知；排入還沒開始的回合存在 `tasks.db`，重啟後照常開始 (已開始過的不再送一次)
- **daemon 封存主對話** (Agent 被刪除或改名、30 天沒有活動)：同你封存主對話，回合已結束的 Thread 一併封存，排入的回合與通知丟棄
- **開始前被拒絕的喚醒** (例如狀態剛改變)：1 分鐘後再試
- **effort**：通知都只是 Thread 回合結束 (`review`、`idle`、`failed`) 時，喚醒回合用 `low`。有下列情形時照 Agent 的設定：
    - 要代你核准或代答、Thread 還有核准沒決定，或同時有稍後喚醒、盯的 MR、其他 Thread 的訊息、你同意的追認
    - 你替這段對話選了思考深度
    - 上一個回合的模型不是 Opus、Sonnet 5.5 與 5.6，Haiku 5.5，Fable 5.1 與 5.2：其他模型中途換 effort 會讓 prompt cache 失效，反而更貴
- **回覆**：你已經看得到每段 Thread 的回覆時，主對話沒有要補充的只回 👍；有失敗、沒有回覆或處理過不受信任任務的 Thread 時，由主對話告訴你結果或原因
- **不通知**：Thread 為了[其他 Thread 的訊息](#互傳訊息)開的回合正常結束，期間沒有 `report`，也沒有取消稍後喚醒、沒有核准等你決定
- **追認**：Thread 記下、撤回[追認](confirmations.md)都不通知主對話；主對話以 `confirm_later` 的 `list` 查看
- **上限**：每段主對話每小時 `wakes_per_hour` 個喚醒回合，超過的通知累積到下一個小時
- **一次放不下**：提示共 112 KiB，其餘的通知留到下一個回合
- **不送達**：主對話已封存時丟棄
    - 主對話 Agent 已改到別的 Environment、Environment 被誘餌檔鎖住時保留，下一次再試
- **顯示**：喚醒回合在主對話中以系統通知顯示，不是你說的；每段 Thread 一列頭像、標題與狀態，下方是它的最後一則回覆 (`chat_wakes.shown` 記 `thread:<id>:<狀態>` 與每行標 `> ` 的回覆，給 Agent 的原文另存)
- **權限**：喚醒回合是 WebUI 的回合，權限詢問由你回答

### 代你核准

主對話以 [`approve_request`](../mcp-tools.md#thread) 代你決定它直接開的 Thread 提出的請求。範圍是主對話 Agent 的 [`approves`](../configuration.md#agents名稱)：GitLab 操作、push 的各種原因、套件、轉送等核准，以及權限詢問 (Bash、Edit 與 Write、網頁、MCP tool、其他 tool、改 Claude 設定)，逐項勾選。預設除了 force push、套件、改 Claude 設定以外都開。

- **拒絕**立即生效，不看種類、模型與筆數；權限詢問要開放了才能拒絕
- **核准**要全部符合：
    - 請求它的不是自己，請求的 Thread 回合還在執行。核准 (不含權限詢問) 在回合結束後仍可以，Thread 之後自動接續 (同時進行的 Thread 已滿時等有空位)；下列情形留給你：
        - 那個回合被停止或失敗、Thread 已開始下一個回合、已封存，或它的任務已取消
        - 回合結束後才以它的名義提出的，或 daemon 重啟過
    - 從 Thread 到最上層主對話沒有一段處理過不受信任的任務，也沒有已封存的
    - 種類在 `approves` 內；`push` 有多個原因、權限詢問同時符合幾類 (例如 Bash 改 Claude 設定) 時每個都要在內，看不懂的原因留給你
    - 內容完整：摘要被截短，或內容被遮蔽、含看不見的字元時留給你 (例如太長的 MR 描述、列不完的 CI 檔)；權限詢問的輸入 64 KiB 以內在給主對話的通知中完整列出；截短的摘要標 `[cut]` 或 `…`
    - 主對話這個回合實際的模型是 Opus 或 Fable，除非 `approve_model = "any"`
    - 設了 `approve_per_turn` (預設不限) 時，這個回合還沒核准滿；滿了的在回合結束後再通知一次，由下一個回合決定
- **不能核准時**：主對話收到原因；模型、範圍或期限不符時你也收到通知。稽核記 `refused` 與原因
- **生效**：預設立即生效，不通知你；之後在待辦的「已處理」 (決定者為主對話)、Thread 的紀錄與稽核 (`approve_request`) 看得到。`approve_delay` 大於 0 時通知你，等那麼多秒才生效，期間可以取消
    - 核准在待辦取消；權限詢問在 Thread 直接拒絕
    - 通知記下生效的時間 (`due_ms`)；請求太長時通知截短內容並註明
    - 稽核寫不進去時不核准；要等待的，通知寫不進去時也不核准
    - 等待期間調長 `approve_delay` 時依新的並再通知一次，調短不提前
    - 生效時重新檢查上面的條件，不再符合就不核准，並通知你自己決定
    - daemon 重啟時排定的消失，留給你決定
- **權限詢問**只允許那一次，不放寬規則；詢問在生效前就會逾時時拒絕核准
    - 主對話閒置時由喚醒得知，回合中以 `read_thread` 的 `prompt` 看到
    - 10 分鐘內沒有人回答就視為拒絕：主對話每小時的喚醒 (`wakes_per_hour`，預設 60) 用完後，Thread 的詢問只能由你回答。Thread 常要詢問時調高它，或直接在 Agent 的 Tool 權限允許常用的指令
    - Tool 權限與 managed-settings 的 `deny` 不會變成詢問，主對話無法放行
- **中間層**：Thread 要最上層主對話的 Agent 開了 `approve_nested` 才能代核准它開的 Thread
    - `approves` 取整條上層都有的，模型、等待與筆數取最嚴的

### 先不打斷你

交給主對話決定的請求先不列給你：待辦、總覽與「等你」都不算，也不發瀏覽器通知。Thread 頁標「主對話決定中，你也可以先決定」，你隨時可以在那裡決定。

下列情形照常列給你，列出後不再收回：

| 情形 | 何時列出 |
|---|---|
| 不能代你核准的 (種類不在 `approves` 內、內容不完整、不受信任等) | 一開始 |
| 主對話不能決定 (模型不符、已封存、這小時的喚醒已用完等) | 發現時 |
| 主對話看過，再通知一次後仍沒有決定 | 那個回合結束後 |
| 主對話還沒決定 | 2 分鐘後 |
| daemon 重啟 | 重啟後 |

- `uran approval list` 與 `uran status` 一律列出全部
- 權限詢問 10 分鐘沒有回答就視為拒絕，從請求時起算：列出時至少還有約 8 分鐘

### 看執行歷程

主對話以 `read_thread` 看它之下任何一層的 Thread。

| 參數 | 內容 |
|---|---|
| 沒有 (`view: texts`) | 最後 20 段 Agent 的文字 |
| `view: steps` | 最多 50 步：tool 呼叫 (輸入前 300 字元與成敗)、權限詢問的回答、回合結束；以 `before` 往前翻頁；翻到底而更早的紀錄已因大小刪除時，附 `earlier_deleted: true` |
| `step: <序號>` | 那一步的完整輸入與結果，各最多 8000 字元 |

- `list_threads` 的 `tree: true` 列出整棵樹；最近有活動的在前，超過 256 KiB 的省略並標 `truncated`
- 內容是已遮蔽登記過的秘密的對話紀錄；每次讀取都寫稽核
- 從 Thread 到主對話有任何一段處理過不受信任的任務時，只給狀態

### 互傳訊息

最上層主對話的 Agent 開了 `peers` (預設關) 時，同一棵樹的 Thread 可以直接傳文字給彼此，不經主對話。

- `list_peers` 列出對象，`send_peer` 送出，`read_peers` 在回合中讀取；主對話不在對象內
- **送達**：回合進行中的 Thread [做完目前這一步就收到](chats.md#回合進行中的訊息)，也可以呼叫 `read_peers`；都沒有時在回合結束後收到
    - 閒置的會被叫醒：開一個回合，計入 `max_active`、`max_tree` 與它自己每小時的 `wakes_per_hour`
    - 待審查、失敗、停止的、還沒開始第一個回合的、任務已取消的，以及請求的核准還沒決定的 Thread 只累積，下一個回合 (含稍後喚醒、核准後的接續) 開始時附上
    - 你排入的下一句先開始，並附上訊息
    - 一個回合放不下的 (提示共 112 KiB) 留到下一個回合
    - 送達時再檢查一次：雙方還在同一棵樹、沒有處理過不受信任的任務、`peers` 還開著
- **不能傳也不能收**：處理過不受信任任務的、已封存的
- 在[其他主機](../hosts.md#thread-互傳訊息)的 Thread 也在對象內，`thread_id` 為 `<主機>:<UUID>`；連續互傳 20 則時通知你一次，不暫停
- 收到的 Thread 看到的是標明來源的資料，不是你或主對話的指示；它的對話以通知列出誰傳了什麼

### 停止

主對話以 `stop_thread` 停止它直接開的 Thread，方向錯了或不再需要時用。

- **進行中的回合**：停止後回到 `idle`，對話、檔案與任務保留，主對話可以接著送新的指示或封存
- **還沒開始的**：取消排入的一句，或配額重置後的續跑
- **主對話排入、還沒送達的訊息**：一併取消
- 同你按「停止」：等待中的權限詢問拒絕，之後才決定的核准不自動接續，已設的[稍後喚醒](schedules.md#稍後喚醒)保留
- 你排入的訊息與追認的回答不清除，照常送出
- 它開的下層 Thread 繼續執行
- Thread 顯示「已由主對話停止」，你收到通知，稽核記 `stop`；主對話不另外收到通知

### 封存

- 主對話 (`close_thread`) 或你可以封存 `idle`、`review`、`failed` 的 Thread；它的任務依上面的表結束
- 封存主對話或 Thread 時，它 `idle`、`review`、`failed` 的 Thread 一併封存，下層也一樣 (遞迴)；回合進行中的 Thread 與它下面的留著，回合結束後由每小時的清理封存；排入還沒開始的 Thread 回合不再開始
- 你可以取消封存 Thread 或主對話 (回到 `idle`)；取消封存 Thread 時，它已結束的任務一併重新開啟 (見上面的表)；取消封存主對話時，它的 Thread 不跟著取消封存；主對話已封存時，它的 Thread 不能取消封存

### 上限

| 項目 | 上限 | 超過時 |
|---|---|---|
| 主對話未封存的 Thread | `max_threads` (1–100，預設 20) | `spawn_thread`、取消封存 Thread 拒絕 |
| 主對話回合進行中 (`running`、`waiting`，含排入還沒開始的) 的 Thread (以直接的上一層計) | `max_active` (1–16，預設 4) | `spawn_thread`、`message_thread` 拒絕 |
| 整棵樹 (最上層主對話之下所有層) 回合進行中的 Thread (同上) | `max_tree` (1–32，預設 8；不小於 `max_active`) | `spawn_thread`、`message_thread` 拒絕 |
| 層數 | 最上層主對話 Agent 的 `thread_depth` (1..=3) | `spawn_thread` 與其他指揮的 tool 拒絕 |
| 喚醒回合 (含[稍後喚醒](schedules.md#稍後喚醒)與[盯 MR](schedules.md#盯-mr)) | 每段主對話每小時 `wakes_per_hour` 個 (1–120，預設 60) | 通知累積 |
| 互傳的訊息 | 每段 Thread 每小時送出 30 則、累積 50 則未讀，每則 4000 字元 | `send_peer` 拒絕 |
| 累積的通知 | 每段主對話 50 則 | 丟棄最舊的 |
| `report` 的摘要 | 4000 字元 | 拒絕 |

每段進行中的 Thread 都是一個 `claude` 程序。Environment 的容器共用一份記憶體上限，把 `max_tree` 調到 8 以上前先確認夠用。

## 介面

### 前端 API

| Method 與路徑 | 用途 |
|---|---|
| `GET /api/chats/threads?id=` | 主對話的所有 Thread，含已封存的，最近有活動的在前；未封存的帶[計畫](chats.md#計畫)的項目 |

- `/api/chats` 與 `/api/chats/events` 的對話多了 `parent` (主對話的 id)、`report` (`{status, summary, ts_ms}`)、`threads` (開過的 Thread 數，含已封存的) 與 `plan` ([計畫](chats.md#計畫))
- Thread 另帶 `task_id` (它的任務)、`model` (最近一個回合實際的模型，還沒有回合時為指定的)、`turn_model`、`effort` (指定的)
- 對話的事件：主對話給 Thread 的一句為 `user`，多 `from` (主對話的 Agent)；喚醒回合的通知為 `notice`
- `/api/chats/threads` 可以訂閱
- op：`chats.threads`

### 對話頁

- 清單：Thread 依[層數](#層數)縮排，緊接在開它的對話底下，每一層一條直線；整組預設收合，開啟的是 Thread 或有 Thread 等你回答時展開
    - 上一層不在清單上 (被篩掉) 時留在原位，不縮排
- 左側清單同樣縮排與收合：滑鼠移到主對話的頭像 (或鍵盤聚焦) 時，頭像變成展開、收合的開關，點它不開啟對話
    - 收合時頭像右下角有「›」；觸控沒有 hover，箭頭一直顯示，點頭像切換
    - 有 Thread 等你的那組排最前，其他依整組最近的活動；整組都封存才移到已封存，主對話被篩掉的 Thread 自成一列並標分支圖示
- 收合時，主對話底下有 Thread 等你回答標「Thread 等你」，並排在最前
- 收合時，主對話底下有 Thread 在執行就在列尾標轉圈與段數；頭像外框仍只表示主對話自己的狀態
- 開過 2 段以上 Thread 的主對話，頭像為方形並標出 Thread 數
- 中間層的 Thread (自己也開過 Thread) 的面板列出它開的 Thread，標題列仍有回到上一層的連結；並排時兩邊不重複列同一段 Thread 的核准
- 主對話或它的 Thread 的[側欄](chats.md#側欄)有「Thread」分頁，分處理中與已封存 (預設收合) 兩組；卡片為頭像 (外框顏色為狀態，有[計畫](chats.md#計畫)時為進度環)、標題 (最多兩行)、完成數「n/m」、最後活動與 `report`
- 等你回答的 Thread 排在最前並標「等你」，其他依更新時間；狀態另有給螢幕閱讀器的文字
- 面板卡片的計畫只顯示進行中的那一項與「還有 n 項 · 展開」(n 為其他沒完成的項目)，展開列出所有項目；已封存的 Thread 只有完成數
- 卡片的「⋯」：開成整頁、在新視窗開啟、封存 (回合已結束的 Thread，先確認，並寫明任務會變成什麼狀態)
- 主對話的通知為卡片：Thread 的標題、Agent、主機、狀態與最後一則回覆 (≤ 2000 字元；超過 600 字元或 12 行時收成一行)；失敗的原因與 `report` 在 Thread 的卡片與頁面。不受信任的 Thread 只有狀態
- 側欄預設收起，有 Thread 等你處理 (等你回答、失敗) 時自動打開；你打開或收起後依你的選擇 (記在瀏覽器)
- 主對話中每個 `spawn_thread` 的結果下方為 Thread 的卡片：頭像、標題 (點了在側欄開啟)、「任務 #N · Agent · model · effort」(沒有的項目不顯示)、狀態，與計畫的勾選清單。執行中的 Thread 預設展開，其他收起只顯示「n/m」，按「n/m」展開或收起。Thread 不在主對話的 Thread 清單時 (清單截斷) 為「開了 Thread」連結；成功的 `read_thread`、`message_thread`、`list_threads`、`close_thread` 連同 `list_peers`、`send_peer`、`read_peers`，連續的合成一列折疊；正常的回合結束不顯示
- 文字中提到的 Thread：你的訊息、主對話給 Thread 的一句與 Agent 的回覆提到這段對話開的 Thread 時，顯示為有底色與圖示的標籤，點了在側欄開啟 (Thread 的對話、窄螢幕為整頁)。只在畫面上，複製的仍是原文
    - 認得標題與 id (完整或開頭 8 碼；顯示標題)。側欄裡的 Thread 沒開過 Thread 時，認得主對話的其他 Thread
    - 短的標題 (不到 5 個全形字或 10 個半形字) 與單一個英文字，加了引號 (`「」`、`『』`、`“”`、`""`) 才算，避免把一般文字認成 Thread
    - 標題相同的看不出是哪一段，只認 id
    - 程式碼區塊、連結內不換；行內程式碼整段是標題或 id 時才換
- Thread 的對話：其他 Thread 傳來的訊息以通知顯示，附頭像、標題與連結；主對話代答的權限詢問標出是誰決定；主對話給的一句標「主對話 Agent」，標題列有回到主對話的連結
- Thread 的提示寫明它的任務，3 步以上的工作要它先以 TaskCreate 列出 (最多 8 項)、做完一項就 TaskUpdate (不用 TodoWrite)；主對話的提示與 `spawn_thread` 的說明要它盡量把工作交給 Thread

畫面見[畫面](screens.md#對話)。

### Agent 頁

「模式」區塊的指揮卡片：開關、其他 Agent (不行、勾選的、全部)、最多幾層、代你核准與它的條件、Thread 數量、Thread 互傳訊息 (都以最上層主對話的 Agent 為準)；放寬時先確認，收窄不必確認。見[畫面](screens.md#agent-頁)。

### CLI

`uran chat list` 多一欄 `PARENT`；`uran agent <名稱> --coordinate <Agent,…>` 設定 `coordinates`，見 [CLI](../cli/README.md)。

### 稽核

| 事件 | 內容 |
|---|---|
| `chat`，`action: spawn`、`message` | 主對話、Thread、Agent、文字的 SHA-256；`spawn` 另記 `target`、`kind` (`mr`、`issue`、`custom`)、`model`、`effort`、`depth`；`via: agent`、`loosening: true` |
| `task` | Thread 的任務：建立 (`add thread <id>`)、指定、claim，封存時的 `done`／`failed`，重新開啟 (`reopen`) |
| `chat`，`action: close` | Thread、`via: agent` |
| `chat`，`action: report` | Thread、`status`、摘要的 SHA-256 |
| `chat`，`action: wake` | 主對話與通知數，或收到互傳訊息的 Thread 與訊息數 (`peers`)；`via: daemon` |
| `chat`，`action: read` | 主對話、Thread、`view`、`step` |
| `chat`，`action: approve_request` | 主對話、Thread、`approval_id` 或 `request_id`、決定、結果、等待的時間、內容的 SHA-256；核准記 `loosening: true`。被拒絕的結果為 `refused`，另記 `reason` |
| `chat`，`action: peer` | 送出與收到的 Thread、文字的 SHA-256；`loosening: true` |

都先寫入，寫不進去就不執行。

## 限制

- Agent 身分沒有認證：同一個容器內的程序可以帶別人的 `X-Uran-Session` 冒用主對話，範圍仍受 `coordinates` 限制，見[已知風險](../security.md#已知風險)
- 主對話能讓 Thread 在 Thread 自己的權限內做任何事，包含 push；也能替 Thread 選範圍內任何 MR、Issue 當任務，Thread 因此能用綁定 MR 的 tool (review、行內留言)，仍受 GitLab 權限設定與核准限制
- Thread 讀到的網頁、repo 內容會出現在它的文字、步驟的結果與互傳的訊息裡，收到的一方要當成資料
- 「不受信任」只看任務的標記：讀過惡意網頁或範圍外 MR 的 Thread 仍算受信任
- 喚醒回合耗用訂閱用量
- 處理過不受信任任務的 Thread (例如 `target` 的建立者不受信任)：`read_thread`、`list_threads` 與通知只給它與它下層的狀態和 `report`，標明不受信任、只能當資料；文字與步驟不給

## 實作位置

- `core/src/commands/`：`threads` (tool、喚醒、上限、Thread 的任務)，對話的回合在 `chat`，`target` 的檢查在 `daemon` (`thread_target`)
- `core/src/chats.rs`：`chats` 的 `parent`、`report`、`depth`、`turn_model`、`turn_effort`，喚醒佇列，Thread 的任務的建立、結束與重新開啟
- `moons/miranda`：tool 的定義與參數檢查
- `moons/titania`：`web/` 的對話頁 Thread 面板，`proto/` 的驗證

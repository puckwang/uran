# Thread

一段[對話](chats.md)可以當主對話：它的 Agent 把工作分給其他 Agent，每件工作是一段 Thread，各有一個[任務](#任務)。Thread 回合結束時，主對話自動被喚醒，看結果、決定下一步，再回報給你。

範例：在對話頁對 Agent `lead` 說「修登入逾時、審 MR !42」。`lead` 以 `spawn_thread` 開兩段 Thread，分給 `dev` (自訂任務) 與 `reviewer` (`target: team/app!42`，MR 任務)。`reviewer` 審完以 `report` 回報待審查；`lead` 被喚醒，讀 Thread 的結果後告訴你「MR !42 有 2 個問題，請看過留言草稿」。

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
  T->>D: report(review_ready, 摘要)
  T-->>D: 回合結束 → 待審查
  D->>C: 喚醒回合：Thread 的狀態與摘要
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
    - [`coordinates`](../configuration.md#agents名稱) 列出的 Agent；`["*"]` 為全部 Agent
- Thread 也可以當主對話，層數見[層數](#層數)
- 沒開指揮時，指揮用的 tool (`spawn_thread`、`message_thread`、`read_thread`、`list_threads`、`close_thread`、`approve_request`) 一律拒絕，也不列在 tool 清單
- 主對話：這個 Agent 在 WebUI 開始的對話 (來源 `web`)
    - 任務回合的對話、`uran agent` 的 session、不受信任的對話不能開 Thread，也不能送下一句給 Thread
- 指揮與回報的 tool 見 [MCP tool](../mcp-tools.md#thread)

### 層數

主對話開的 Thread 是第 1 層，Thread 開的 Thread 是第 2 層，以此類推。

- 上限是整棵樹最上層主對話 Agent 的 [`thread_depth`](../configuration.md#agents名稱) (1..=3，預設 1：Thread 不再開 Thread)
- 第 n 層的 Thread 在 n 小於上限時可以再開 Thread，範圍依它自己 Agent 的指揮模式與 `coordinates`
- 第 n 層的 Thread 的喚醒通知送給它的上一層 (開它的那段對話)，不是最上層
- 代你核准 (`approves`、`approve_request`) 只有最上層的主對話能用：上一層是 Thread 時不通知、`approve_request` 拒絕
    - 到期生效前 Thread 請求的回合已結束 (例如你按了停止) 時不核准，留給你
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
| 失敗 (逾時、停止、daemon 重啟) | 維持 `claimed`，主對話可以 `message_thread` 重試 |
| 封存 (你、主對話的 `close_thread`、連帶封存、daemon 封存) | 還沒結束的：封存前為待審查、閒置的為 `done`，失敗的為 `failed`；寫任務事件與稽核 |
| 任務重新開啟、你在對話頁取消封存 Thread | Thread 已封存時取消封存 (回到閒置)；任務已結束 (`done`、`failed`、`cancelled`) 時回到 `claimed`；主對話已封存、Agent 被刪除或改名、上限、同一個 MR、Issue 已有其他進行中的任務時拒絕，兩者都不變；稽核記 `loosening` |
| 任務在任務頁被取消 | daemon 在 1 秒內停止 Thread 的回合，Thread 變失敗；重新開啟任務之前，`message_thread` 與你送出的下一句都拒絕並說明 |
| 刪除 (對話的[清理](chats.md#設定與資料)) | 還沒結束的：同封存 (已封存的依封存前的狀態)，結果為 `the thread was deleted by cleanup` |

- 遷移前已存在的 Thread 沒有任務

### Thread

- **建立**：來源 `web`、記下主對話；第一句是主對話給的文字
    - 標題是文字的第一行
    - 計入 WebUI 未封存對話的 200 段上限
    - `model`、`effort` 存在 Thread 上，之後的每個回合 (含 `message_thread`、喚醒、你送出的下一句) 都沿用；省略時用 Thread Agent 的設定。effort 以另一個 session 設定檔 (`session-effort-<effort>.json`) 帶入
- **提示**：主對話給的每一句都標明來自主對話 (Agent 名稱)，不是你說的
    - Thread 只在符合它的權限與規則時照做
- **權限**：Thread 的 Agent 自己的 Tool 權限、`permission_mode`，與一般對話相同
    - 權限詢問只問你；主對話看得到 `waiting`，不能回答
- **時限、16 MiB、清理**：與一般對話相同
- **你也可以操作**：在對話頁送下一句、停止、允許權限詢問、封存、取消封存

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
| `waiting` | 等你回答：tool 名稱 |
| `review`、`idle`、`failed` | 狀態與最後一次 `report` 的摘要；`idle` 但有等待中的[稍後喚醒](schedules.md#稍後喚醒) (沒有回報 `blocked`) 時不通知 |
| (回合中) 請求的核准在主對話的 `approves` 內，上一層是最上層的主對話 | 核准的 id、類型與內容，可以 [`approve_request`](../mcp-tools.md#thread) 代你決定 |

- **送達**：主對話為 `idle`、`review`、`failed` 時，daemon 開一個喚醒回合，附上累積的通知
    - 主對話回合進行中時，通知累積到下一次
    - 你送出下一句時，累積的通知一併附上 (回合開始後才算送達，不算喚醒回合)
    - 通知標明是 Thread 寫的資料，不是指示
- **daemon 重啟**：回合進行中的 Thread 改為 `failed`，主對話收到通知；排入還沒開始的回合存在 `tasks.db`，重啟後照常開始 (已開始過的不再送一次)
- **daemon 封存主對話** (Agent 被刪除或改名、30 天沒有活動)：同你封存主對話，回合已結束的 Thread 一併封存，排入的回合與通知丟棄
- **開始前被拒絕的喚醒** (例如狀態剛改變)：1 分鐘後再試
- **上限**：每段主對話每小時 12 個喚醒回合，超過的通知累積到下一個小時
- **不送達**：主對話已封存時丟棄
    - 主對話 Agent 已改到別的 Environment、已達 16 MiB、Environment 被誘餌檔鎖住時保留，下一次再試
- **顯示**：喚醒回合在主對話中以系統通知顯示，不是你說的；每段 Thread 一列頭像、標題與狀態 (`chat_wakes.shown` 記 `thread:<id>:<狀態>`，給 Agent 的原文另存)
- **權限**：喚醒回合是 WebUI 的回合，權限詢問由你回答

### 封存

- 主對話 (`close_thread`) 或你可以封存 `idle`、`review`、`failed` 的 Thread；它的任務依上面的表結束
- 封存主對話或 Thread 時，它 `idle`、`review`、`failed` 的 Thread 一併封存，下層也一樣 (遞迴)；回合進行中的 Thread 與它下面的留著，回合結束後由每小時的清理封存；排入還沒開始的 Thread 回合不再開始
- 你可以取消封存 Thread 或主對話 (回到 `idle`)；取消封存 Thread 時，它已結束的任務一併重新開啟 (見上面的表)；取消封存主對話時，它的 Thread 不跟著取消封存；主對話已封存時，它的 Thread 不能取消封存

### 上限

| 項目 | 上限 | 超過時 |
|---|---|---|
| 主對話未封存的 Thread | 20 段 | `spawn_thread`、取消封存 Thread 拒絕 |
| 主對話回合進行中 (`running`、`waiting`，含排入還沒開始的) 的 Thread (以直接的上一層計) | 4 段 | `spawn_thread`、`message_thread` 拒絕 |
| 整棵樹 (最上層主對話之下所有層) 回合進行中的 Thread (同上) | 8 段 | `spawn_thread`、`message_thread` 拒絕 |
| 層數 | 最上層主對話 Agent 的 `thread_depth` (1..=3) | `spawn_thread` 與其他指揮的 tool 拒絕 |
| 喚醒回合 (含[稍後喚醒](schedules.md#稍後喚醒)) | 每段主對話每小時 12 個 | 通知累積 |
| 累積的通知 | 每段主對話 50 則 | 丟棄最舊的 |
| `report` 的摘要 | 4000 字元 | 拒絕 |

## 介面

### 前端 API

| Method 與路徑 | 用途 |
|---|---|
| `GET /api/chats/threads?id=` | 主對話的所有 Thread，含已封存的，最近有活動的在前；未封存的帶[計畫](chats.md#計畫)的項目 |

- `/api/chats` 與 `/api/chats/events` 的對話多了 `parent` (主對話的 id)、`report` (`{status, summary, ts_ms}`)、`threads` (開過的 Thread 數，含已封存的) 與 `plan` ([計畫](chats.md#計畫))
- Thread 另帶 `task_id` (它的任務)、`model` (最近一個回合實際的模型，還沒有回合時為指定的)、`effort` (指定的)
- 對話的事件：主對話給 Thread 的一句為 `user`，多 `from` (主對話的 Agent)；喚醒回合的通知為 `notice`
- `/api/chats/threads` 可以訂閱
- op：`chats.threads`

### 對話頁

- 清單：Thread 縮排收在主對話底下，預設收合；開啟的是 Thread 或有 Thread 等你回答時展開
- 收合時，主對話底下有 Thread 等你回答標「Thread 等你」，並排在最前
- 開過 2 段以上 Thread 的主對話，頭像為方形並標出 Thread 數
- 中間層的 Thread (自己也開過 Thread) 的面板列出它開的 Thread，標題列仍有回到上一層的連結；並排時兩邊不重複列同一段 Thread 的核准
- 開啟主對話或它的 Thread 時，右側可打開 Thread 面板，分處理中與已封存 (預設收合) 兩組；卡片為頭像 (外框顏色為狀態，有[計畫](chats.md#計畫)時為進度環)、標題 (最多兩行)、完成數「n/m」、最後活動與 `report`
- 等你回答的 Thread 排在最前並標「等你」，其他依更新時間；狀態另有給螢幕閱讀器的文字
- 面板卡片的計畫只顯示進行中的那一項與「還有 n 項 · 展開」(n 為其他沒完成的項目)，展開列出所有項目；已封存的 Thread 只有完成數
- 卡片的「⋯」：開成整頁、在新視窗開啟、封存 (回合已結束的 Thread，先確認，並寫明任務會變成什麼狀態)
- 主對話的通知只有狀態；失敗的原因與 `report` 在 Thread 的卡片與頁面
- Thread 面板預設收起，有 Thread 等你處理 (等你回答、失敗) 時自動打開；你打開或收起後依你的選擇 (記在瀏覽器)。收起時標題列右側 (「⋯」之前) 有「Thread」按鈕，有 Thread 等你處理時按鈕上有一個點
- 主對話中每個 `spawn_thread` 的結果下方為 Thread 的卡片：頭像、標題 (點了在右分割開啟)、「任務 #N · Agent · model · effort」(沒有的項目不顯示)、狀態，與計畫的勾選清單。執行中的 Thread 預設展開，其他收起只顯示「n/m」，按「n/m」展開或收起。Thread 不在主對話的 Thread 清單時 (清單截斷) 為「開了 Thread」連結；成功的 `read_thread`、`message_thread`、`list_threads`、`close_thread` 連續的合成一列折疊；正常的回合結束不顯示
- Thread 的對話：主對話給的一句標「主對話 Agent」，標題列有回到主對話的連結
- Thread 的提示寫明它的任務，要它動手前以 TaskCreate 列 3–8 項、做完一項就 TaskUpdate (不用 TodoWrite)；主對話的提示與 `spawn_thread` 的說明要它盡量把工作交給 Thread

畫面見[畫面](screens.md#對話)。

### Agent 頁

「模式」區塊的指揮卡片：開關、其他 Agent (不行、勾選的、全部)、最多幾層 (以最上層主對話的 Agent 為準)、代你核准；放寬時先確認，收窄不必確認。見[畫面](screens.md#agent-頁)。

### CLI

`uran chat list` 多一欄 `PARENT`；`uran agent <名稱> --coordinate <Agent,…>` 設定 `coordinates`，見 [CLI](../cli/README.md)。

### 稽核

| 事件 | 內容 |
|---|---|
| `chat`，`action: spawn`、`message` | 主對話、Thread、Agent、文字的 SHA-256；`spawn` 另記 `target`、`kind` (`mr`、`issue`、`custom`)、`model`、`effort`、`depth`；`via: agent`、`loosening: true` |
| `task` | Thread 的任務：建立 (`add thread <id>`)、指定、claim，封存時的 `done`／`failed`，重新開啟 (`reopen`) |
| `chat`，`action: close` | Thread、`via: agent` |
| `chat`，`action: report` | Thread、`status`、摘要的 SHA-256 |
| `chat`，`action: wake` | 主對話、通知數；`via: daemon` |

都先寫入，寫不進去就不執行。

## 限制

- Agent 身分沒有認證：同一個容器內的程序可以帶別人的 `X-Uran-Session` 冒用主對話，範圍仍受 `coordinates` 限制，見[已知風險](../security.md#已知風險)
- 主對話能讓 Thread 在 Thread 自己的權限內做任何事，包含 push；也能替 Thread 選範圍內任何 MR、Issue 當任務，Thread 因此能用綁定 MR 的 tool (review、行內留言)，仍受 GitLab 權限設定與核准限制
- `read_thread` 只回 Agent 的文字與 `report`；Thread 讀到的網頁、repo 內容可能出現在它的文字裡，主對話要當成資料
- 喚醒回合耗用訂閱用量
- 處理過不受信任任務的 Thread (例如 `target` 的建立者不受信任)：`read_thread`、`list_threads` 與通知都不給它的 `report` 與文字

## 實作位置

- `core/src/commands/`：`threads` (tool、喚醒、上限、Thread 的任務)，對話的回合在 `chat`，`target` 的檢查在 `daemon` (`thread_target`)
- `core/src/chats.rs`：`chats` 的 `parent`、`report`、`depth`、`turn_model`、`turn_effort`，喚醒佇列，Thread 的任務的建立、結束與重新開啟
- `moons/miranda`：tool 的定義與參數檢查
- `moons/titania`：`web/` 的對話頁 Thread 面板，`proto/` 的驗證

# Thread

一段[對話](chats.md)可以當主對話：它的 Agent 把工作分給其他 Agent，每件工作是一段 Thread。Thread 回合結束時，主對話自動被喚醒，看結果、決定下一步，再回報給你。

範例：在對話頁對 Agent `lead` 說「修登入逾時、審 MR !42」。`lead` 以 `spawn_thread` 開兩段 Thread，分給 `dev` 與 `reviewer`。`reviewer` 審完以 `report` 回報待審查；`lead` 被喚醒，讀 Thread 的結果後告訴你「MR !42 有 2 個問題，請看過留言草稿」。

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
- 回合之間沒有程序在執行。spawn、message 送出後，daemon 在 1 秒內開始那個回合

## 行為

### 誰能指揮

- Agent 開了[指揮](modes.md) ([`modes`](../configuration.md#agents名稱) 含 `coordinate`) 時，它的主對話可以指揮：
    - 自己 (一律可以)
    - [`coordinates`](../configuration.md#agents名稱) 列出的 Agent；`["*"]` 為全部 Agent
- 每個 Agent 另設 Thread 最多幾層 ([`thread_depth`](../configuration.md#agents名稱))，目前仍只有兩層 (見下)
- 沒開指揮時，指揮用的 tool (`spawn_thread`、`message_thread`、`read_thread`、`list_threads`、`close_thread`、`approve_request`) 一律拒絕，也不列在 tool 清單
- 主對話：這個 Agent 在 WebUI 開始的對話 (來源 `web`)
    - 任務回合的對話、`uran agent` 的 session、不受信任的對話不能開 Thread，也不能送下一句給 Thread
    - Thread 不能再開 Thread (只有兩層)
- 指揮與回報的 tool 見 [MCP tool](../mcp-tools.md#thread)

### Thread

- **建立**：來源 `web`、記下主對話；第一句是主對話給的文字
    - 標題是文字的第一行
    - 計入 WebUI 未封存對話的 200 段上限
- **提示**：主對話給的每一句都標明來自主對話 (Agent 名稱)，不是你說的
    - Thread 只在符合它的權限與規則時照做
- **權限**：Thread 的 Agent 自己的 Tool 權限、`permission_mode`、模型，與一般對話相同
    - 權限詢問只問你；主對話看得到 `waiting`，不能回答
- **時限、16 MiB、清理**：與一般對話相同
- **你也可以操作**：在對話頁送下一句、停止、允許權限詢問、封存、取消封存

### 狀態

Thread 的狀態沿用[對話的狀態](chats.md#狀態)，另加 `review`。

| 狀態 | 何時進入 | 可以做 |
|---|---|---|
| `review` 待審查 | 回合中以 `report` 回報 `review_ready`，回合正常結束時 | 同 `idle`：送出下一句、封存 |

- 送出下一句後回到 `running`；回合沒有正常結束 (停止、逾時、失敗) 時照一般規則
- 任何對話都可以進入 `review`，只是只有 Thread 有 `report`

### 喚醒

Thread 進入下列狀態時，主對話收到一則通知：

| Thread 進入 | 通知 |
|---|---|
| `waiting` | 等你回答：tool 名稱 |
| `review`、`idle`、`failed` | 狀態與最後一次 `report` 的摘要 |
| (回合中) 請求的核准在主對話的 `approves` 內 | 核准的 id、類型與內容，可以 [`approve_request`](../mcp-tools.md#thread) 代你決定 |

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

- 主對話 (`close_thread`) 或你可以封存 `idle`、`review`、`failed` 的 Thread
- 封存主對話時，它 `idle`、`review`、`failed` 的 Thread 一併封存；回合進行中的 Thread 留著；排入還沒開始的 Thread 回合不再開始
- 你可以取消封存 Thread 或主對話 (回到 `idle`)；取消封存主對話時，它的 Thread 不跟著取消封存；主對話已封存時，它的 Thread 不能取消封存

### 上限

| 項目 | 上限 | 超過時 |
|---|---|---|
| 主對話未封存的 Thread | 20 段 | `spawn_thread`、取消封存 Thread 拒絕 |
| 主對話回合進行中 (`running`、`waiting`，含排入還沒開始的) 的 Thread | 4 段 | `spawn_thread`、`message_thread` 拒絕 |
| 喚醒回合 | 每段主對話每小時 12 個 | 通知累積 |
| 累積的通知 | 每段主對話 50 則 | 丟棄最舊的 |
| `report` 的摘要 | 4000 字元 | 拒絕 |

## 介面

### 前端 API

| Method 與路徑 | 用途 |
|---|---|
| `GET /api/chats/threads?id=` | 主對話的所有 Thread，含已封存的，最近有活動的在前；未封存的帶[計畫](chats.md#計畫)的項目 |

- `/api/chats` 與 `/api/chats/events` 的對話多了 `parent` (主對話的 id)、`report` (`{status, summary, ts_ms}`)、`threads` (開過的 Thread 數，含已封存的) 與 `plan` ([計畫](chats.md#計畫))
- 對話的事件：主對話給 Thread 的一句為 `user`，多 `from` (主對話的 Agent)；喚醒回合的通知為 `notice`
- `/api/chats/threads` 可以訂閱
- op：`chats.threads`

### 對話頁

- 清單：Thread 縮排收在主對話底下，預設收合；開啟的是 Thread 或有 Thread 等你回答時展開
- 開過 2 段以上 Thread 的主對話，頭像為方形並標出 Thread 數
- 開啟主對話或它的 Thread 時，右側可打開 Thread 面板，分處理中與已封存 (預設收合) 兩組；卡片為頭像 (外框顏色為狀態，有[計畫](chats.md#計畫)時為進度環)、標題 (最多兩行)、完成數「n/m」、最後活動與 `report`
- 面板卡片的計畫只顯示進行中的那一項與「還有 n 項 · 展開」(n 為其他沒完成的項目)，展開列出所有項目；已封存的 Thread 只有完成數
- 卡片的「⋯」：開成整頁、在新視窗開啟、封存 (回合已結束的 Thread，先確認)
- 主對話的通知只有狀態；失敗的原因與 `report` 在 Thread 的卡片與頁面
- Thread 面板預設收起，有 Thread 等你處理 (等你回答、失敗) 時自動打開；你打開或收起後依你的選擇 (記在瀏覽器)。收起時標題列右側 (「⋯」之前) 有「Thread」按鈕，有 Thread 等你處理時按鈕上有一個點
- 主對話中每個 `spawn_thread` 的結果下方為 Thread 的卡片：頭像、標題 (點了在右分割開啟)、Agent、狀態，與計畫的勾選清單。執行中的 Thread 預設展開，其他收起只顯示「n/m」，按「n/m」展開或收起。Thread 不在主對話的 Thread 清單時 (清單截斷) 為「開了 Thread」連結；成功的 `read_thread`、`message_thread`、`list_threads`、`close_thread` 連續的合成一列折疊；正常的回合結束不顯示
- Thread 的對話：主對話給的一句標「主對話 Agent」，標題列有回到主對話的連結
- Thread 的提示要它動手前先以 Task 工具列出計畫、做完一項就更新；主對話的提示與 `spawn_thread` 的說明要它盡量把工作交給 Thread

畫面見[畫面](screens.md#對話)。

### Agent 頁

「模式」區塊的指揮卡片：開關、其他 Agent (不行、勾選的、全部)、最多幾層、代你核准；放寬時先確認，收窄不必確認。見[畫面](screens.md#agent-頁)。

### CLI

`uran chat list` 多一欄 `PARENT`；`uran agent <名稱> --coordinate <Agent,…>` 設定 `coordinates`，見 [CLI](../cli/README.md)。

### 稽核

| 事件 | 內容 |
|---|---|
| `chat`，`action: spawn`、`message` | 主對話、Thread、Agent、文字的 SHA-256；`via: agent`、`loosening: true` |
| `chat`，`action: close` | Thread、`via: agent` |
| `chat`，`action: report` | Thread、`status`、摘要的 SHA-256 |
| `chat`，`action: wake` | 主對話、通知數；`via: daemon` |

都先寫入，寫不進去就不執行。

## 限制

- Agent 身分沒有認證：同一個容器內的程序可以帶別人的 `X-Uran-Session` 冒用主對話，範圍仍受 `coordinates` 限制，見[已知風險](../security.md#已知風險)
- 主對話能讓 Thread 在 Thread 自己的權限內做任何事，包含 push
- `read_thread` 只回 Agent 的文字與 `report`；Thread 讀到的網頁、repo 內容可能出現在它的文字裡，主對話要當成資料
- 喚醒回合耗用訂閱用量
- 處理過不受信任任務的 Thread (例如以「立即開始」接續它)：`read_thread`、`list_threads` 與通知都不給它的 `report` 與文字

## 實作位置

- `core/src/commands/`：`threads` (tool、喚醒、上限)，對話的回合在 `chat`
- `core/src/tasks/`：`chats` 的 `parent`、`report` 與喚醒佇列
- `moons/miranda`：tool 的定義與參數檢查
- `moons/titania`：`web/` 的對話頁 Thread 面板，`proto/` 的驗證

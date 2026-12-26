# 對話

在 WebUI 對 Agent 下指令、即時看它的輸出、回答它的權限詢問、接著講下一句。任務回合 (任務面板的「開始」) 也是一段對話，結束後可以接續。整體的連線與權限見 [WebUI](README.md)。

範例：在「新增對話」選 Agent `main`，輸入「在 team/app 加上匯出 CSV」。畫面即時顯示 Agent 的文字、tool 呼叫與結果。它要執行 `npm test` 時出現權限詢問，按「允許」。回合結束後輸入「檔名加上日期」，Agent 接著同一段對話繼續。

## 運作原理

每一回合是 core daemon 在 Agent 所屬 Environment 的容器內啟動的一個 `claude -p`，回合之間沒有程序在執行。下一句用同一個 id 接續。

```mermaid
sequenceDiagram
  participant U as 瀏覽器
  participant D as core daemon
  participant C as 容器內的 claude
  U->>D: 開始 (Agent、文字或任務)
  D->>C: 啟動 claude -p，指定對話 id
  C-->>D: 輸出事件
  D-->>U: 遮蔽秘密後存檔，推送
  C->>D: 權限詢問，經 miranda
  D-->>U: 顯示 tool 與輸入
  U->>D: 允許或拒絕
  D-->>C: 結果
  C-->>D: 回合結束
  U->>D: 下一句
  D->>C: 啟動 claude -p，接續同一個 id
```

titania 只轉送請求與顯示結果，不啟動程序，也不保存對話。

## 行為

### 開始

| 方式 | 入口 | 結果 |
|---|---|---|
| 新對話 | 左側導覽的「新增對話」、全部對話與 Agent 頁的「新對話」 (新對話的畫面，不是對話框) | 以輸入的第一句開始第一回合 |
| 立即開始 | 任務面板，`queued` 的任務 | daemon 以 Agent 的名義 claim 任務並開始 (任務回合) |
| 繼續對話 | 任務面板，這個任務有對話時 | 開啟那段對話 |

| 情況 | 結果 |
|---|---|
| Environment 被誘餌檔鎖住，或容器的掛載、managed 設定不符 | 409，回傳原因 |
| Environment 的容器沒在執行 | 先啟動容器 |
| 稽核寫不進去 | 拒絕，不啟動 |
| 立即開始：任務指定給別的 Agent | 只能用那個 Agent |
| 立即開始：接續的對話是 Thread | 409 (Thread 有自己的任務) |
| 立即開始：任務沒有指定 | 要選 Agent，任務改為指定給它 |
| 立即開始：Agent 沒開任務佇列 | 409 |
| 立即開始：不受信任的任務 | 要在確認對話框勾選同意 (`untrusted_ok`)；沒有同意時 409 (舊版已核准的 `auto untrusted` 也可以) |
| 立即開始：GitLab 任務而 oberon 沒連線 | 409 |
| 立即開始：任務保留中 (還在向 GitLab 確認、等你回答或核准) | 409，說明在等什麼 |
| 立即開始：[觸發者限制](../tasks.md#claude-訂閱的觸發者限制)不允許開始這個任務 | 409 |
| 立即開始：選「接續」這個 Agent 的一段 `idle` 對話 | 任務在那段對話的下一回合處理 |
| 接續：Agent 已改到別的 Environment | 409，要開新對話 (對話固定在建立時的 Environment) |
| 接續：Environment 改名後 | 可以：改名時對話跟著改成新名稱 |

- 新對話與立即開始的回合在觸發者限制下都以 Environment 的容器判斷，與 `uran agent` 相同。
- 立即開始的提示不含 GitLab 上的文字。

### 回合

- **時限**：[`web.chat_minutes`](../configuration.md#web) (預設 300 分鐘)，含立即開始的回合；到了由 daemon 停止，下一句接續同一個 session
    - 等使用者回答權限詢問的時間不計入，最多不計入時限本身 (牆上時間最多兩倍)；10 分鐘沒回答而逾時的計入
- **背景工作**：Agent 已回答完，但它啟動的背景指令還沒結束時，claude 會等它們，回合還算進行中
    - 閒置 (沒有任何輸出) 超過 [`web.background_minutes`](../configuration.md#web) (預設 10 分鐘) 時，daemon 停止這個回合的 claude 與它的背景指令。回合算正常結束，對話與待辦的通知列出停止的指令 (最多 5 個)，並寫入稽核
    - claude 自己也有等待上限，可能更早結束
    - 要在回合後繼續執行的程式 (例如 dev server) 用 `uran-bg` 啟動，不受影響
- **容器暫時不能用**：Environment 的容器要等 session 結束才能重建，或起不來時，送出的一句、排入的訊息、Thread、喚醒與排程都留著，可以用時自動開始，並在待辦通知一次
    - 等 session 結束：每 30 秒看一次，不限次數
    - 起不來：30 秒後再試，間隔每次加倍；第 6 次仍失敗才標為失敗並寫明原因
    - 等待中的 Thread 可以停止 (`uran chat stop` 除外) 或封存，那一句就不再執行；暫停中的排程按「立即執行」不等，直接回報失敗
    - 新對話的第一句不排入，直接回報錯誤
- **權限**：Agent 的 Tool 權限、`permission_mode`、LSP 與 plugin，與 `uran agent` 相同
    - 不受信任的任務留下的對話，接續的回合也不載入會執行 repo 程式的 LSP
    - 對話一旦處理過不受信任 (或已刪除) 的任務就一直是不受信任：之後接著開受信任的任務，或送出下一句都一樣
- **流程**：以 `/流程` 開始，進度顯示在對話中，見[在對話中](flows.md#在對話中)
- **等你處理**：這段對話要核准的、[要審核的留言與變更](reviews.md)以卡片列在對話最下方，直接核准、拒絕或開啟審核
    - [主對話決定中](threads.md#先不打斷你)的另外列出，按「自己決定」開啟；詢問也標明主對話決定中，清單不標「等你」
- **模型與思考深度**：Agent 的 `model`、`effort`，或這段對話指定的
    - 在輸入框下方選；指定的存在對話 (`chats.turn_model`、`chats.turn_effort`)，之後的每個回合 (含喚醒、續跑) 都沿用，不改 Agent 的設定
    - 下一個回合起生效：進行中的回合，連同途中送達與「立即送出」的訊息，仍用原本的模型；Thread 也能改，蓋過 `spawn_thread` 指定的
    - 選「Agent 的設定」取消指定，之後跟著 Agent 的設定變
    - claude 接續 session 時會沿用上一個回合的模型。指定過 (對話或 Agent，記在 `chats.passed_model`) 又改回都沒有指定時，接續的回合帶入全域與 Environment 的 settings.json 的 `env.ANTHROPIC_MODEL` 或 `model`，都沒有時帶入 `default`；不看 repo 內的 `.claude/settings.json`
- **claude 的 session**：claude 輸出 `system` `init` 之後才算建立：之後的回合 `--resume`，之前 (含在 init 之前就失敗的回合) 下一回合仍建立新的
- **長度**：對話的紀錄再大也能一直接著說；每段保留最近約 256 MiB 的紀錄，見[設定與資料](#設定與資料)
    - 只影響畫面上看得到的紀錄；Agent 記得的內容由 claude 自己的對話歷史決定
- **下一句**：`idle`、`review`、`failed` 的對話直接開始下一個回合
    - 回合進行中 (`running`、`waiting`) 送出時排入，最多 5 則，Agent [做完目前這一步就收到](#回合進行中的訊息)；回合結束前沒收到的合併成一句 (以空行分隔)，自動開始下一個回合
    - Agent 可約好[稍後喚醒](schedules.md#稍後喚醒)這段對話，下一次的時間在標題旁，點開可立即喚醒或取消
    - Agent 可把先做的決定記成[追認](confirmations.md)，在對話中直接同意或修改；你的修改是下一個回合，回合進行中就等它結束
    - 排入的訊息顯示在輸入框上方，可逐則「立即送出」或取消；停止回合 (停止前排入的)、封存時一併清除
    - 排入的訊息存在 `tasks.db`，daemon 重啟後仍在
    - 回合結束後開始不了 (例如容器啟動失敗) 時不重試，對話中記下原因與沒送出的原文 (可以複製，超過長度時標示已截斷)
- **模型的顯示**：輸入框下方顯示最近一個回合實際使用的模型 (claude 回報，記在 `chats.model`)，有指定思考深度時接在後面；還沒有回合或剛改過時為接下來要用的模型
- **回合結束**：對話是閒置或待審查、最後一則不是你的訊息時，對話底部顯示綠色的「回合結束，等你的下一句」與時間
- **停止**：10 秒內停止這個回合 (含容器內的 claude)，對話回到 `idle`；回合還在啟動時也可以停止
    - 會清掉排入的訊息，或會影響任務時先確認，並列出任務目前的狀態
    - 容器引擎斷線等異常結束的回合，同樣先停止容器內的 claude，對話才變成 `failed`；下一個回合開始前再停一次
    - 回合 claim 的任務標為 `failed`
- **任務結束**：Agent 以 `complete_task` 結束任務後，對話留著，可以再送下一句
    - 之後的回合沒有 claim 中的任務
- **Agent 的選擇題** (Claude Code 的 `AskUserQuestion`)：只在能回答權限詢問的回合開放，其他回合與 Thread (主對話讀不到選擇題，問題要寫在回覆裡) 以 `--disallowedTools` 關掉
    - 不當成權限詢問：core 直接拒絕這個 tool 呼叫，並告訴 Agent 問題已顯示、先做不受答案影響的部分，沒有能做的才結束回合
    - 你在回合進行中就可以回答，Agent [做完目前這一步就收到](#回合進行中的訊息)；還沒回答的對話列在[待辦](inbox.md)的「提問」
    - 對話中照 tool 呼叫的內容顯示題目與選項 (純文字)；隱藏 tool 呼叫時也顯示
    - 你的上一則訊息之後的題目都可以回答 (Agent 分成好幾次呼叫時合併成一張)，回合已結束時可以點。一次顯示一題，選項有 A、B、C 代號與說明；label 結尾的 `(Recommended)`、`(推薦)` 改成「推薦」標籤，送出的文字不含它
    - 只有一題單選：點了即送出
    - 其他：單選點了到下一題，複選勾好按「下一題」，`1/3` 旁的箭頭可來回看；都答了按「送出回答」，送出的是下一句「題目：選項」(多題時每題一行)
    - 「略過」：這一題送出「略過 (不回答)」；只有一題時直接送出
    - 有下一句之後收成一行，展開看題目與選項
    - 每題另有「其他」，可自行輸入回答 (最多 1000 字，換行與連續空白併成一個空格)：單選題選了「其他」取代原本的選項，複選題加在選項之後；單選的一題按 Enter 或「送出回答」送出，多題時 Enter 到下一題
    - 也可以直接在輸入框回答；一次呼叫的題目超過 4 題、選項超過 6 個、文字超過 1000 字或輸入被截斷時照一般 tool 呼叫顯示
- **任務回合** (立即開始、批次分派)：權限詢問同樣由你回答；不受信任的任務除外，一律拒絕
- **等核准**：回合中的 tool 呼叫要核准時，回合不結束，等你決定最多 10 分鐘，見 [MCP tool](../mcp-tools.md)
    - 來源為 `web` 的回合：等待的時間不計入時限，同權限詢問
    - 任務回合：計入時限
- **核准後自動接續**：回合在等核准時已經結束 (10 分鐘還沒決定、逾時)，之後你核准或拒絕了這個回合的核准；或回合中核准、但 miranda 已不再等待而沒有用掉的，回合結束後也接續
    - 對話是 `idle`、`review`、`failed` 時，daemon 自動送出下一句：`[uran] 核准 #<id> (<類型>) 已核准，請繼續。` 或 `…已拒絕。`，並依類型說明要不要重新呼叫 tool (`package`、`forward`、`transfer`、`reply` 由 uran 執行)
    - Agent 在回合中已收到同意的 `ask` 不再接續
    - 同一個回合有多個核准時，最後一個決定後送一次，列出每一個的結果
    - 對話是 `closed`、正在回合中、已經送出下一句、回合是你按「停止」結束的時不送；任務回合也一樣送，規則同送出下一句
    - 送不出去時 (Agent 已刪除、Environment 無法啟動等) 對話顯示一則失敗的結果，不再重試，要你自己送出下一句
    - 同一個請求在之後的回合再提出時沿用同一個核准，接續的是最後提出的那個回合
    - 在終端機以 `uran agent` 開的 session 不會自動接續，要你告訴 Agent

### 送出

按下送出後，訊息立刻出現在對話的最後，旁邊以同步圖示標示送出中；core 收下後圖示消失。會排入的顯示在輸入框上方。

- 可以接著送下一則。同一段對話一次送一則，順序不變
- **沒有送出**：訊息留著並寫原因，按「重試」再送，或按「取回」連同檔案放回輸入框。後面等著的也停下來，不會先送
- 排在前一則後面或還在上傳檔案的也可以「取回」。已交給 core 的不能
- 不會重複送：每則有自己的編號 (`request`，UUID)，重試時相同，core 在 24 小時內對同一個編號只執行一次。連線中斷但其實已送到的，讀到後自動換成對話裡的那一則
- 新對話的第一句與[大廳](lobby.md)相同；新對話一次開一段
- `/流程` 要等 core 開始流程才結束，不先顯示
- 只留在這個分頁的記憶體：重新整理時瀏覽器會先詢問；登出時清除

### 回合進行中的訊息

範例：Agent 正在跑測試，你送出「先不要改 API」。測試跑完它就讀到，不必等整個回合結束。按「立即送出」則連測試也中斷。

| 做法 | Agent 何時收到 | 進行中的 tool |
|---|---|---|
| 送出 (Enter) | 目前的 tool 做完時 | 照常做完 |
| 立即送出 (⌘Enter、Ctrl+Enter，或排入那一列的「立即送出」) | 立刻 | 中斷，Agent 接著處理你的訊息 |

- **適用的訊息**：你送出的下一句、主對話以 `message_thread` 給 Thread 的、Thread 的[通知](threads.md#喚醒)、Thread [互傳](threads.md#互傳訊息)的。立即送出只能用在你自己的訊息
- **送出**：tool 做完時，managed 的 PostToolUse、PostToolUseFailure hook 向 core 拿等著的訊息，以 `additionalContext` 附在 tool 結果後面，請 Agent 先停下來讀
    - claude 的輸出出現這次 hook 的結果才算收到，之前仍在排入中；10 秒內沒有出現就在下一個 tool 做完時再交
    - Agent 沒有再用 tool 時，由下一個回合送出
    - 一次最多約 9000 bytes。放不下的訊息不截斷：請 Agent 做完這一步就結束回合，再由下一個回合送出
        - Thread 的通知只有請主對話決定的請求這樣做；其他放不下的 (例如很長的回報) 留到回合結束，不擋住後面的通知
    - subagent 的 tool 不觸發：訊息交給主要的 Agent
- **立即送出**：同一個 claude 程序中斷目前的動作後接著處理，回合不結束，做到一半的 tool 結果可能不完整
    - 正在等你回答的權限詢問與選擇題作廢
    - 回合剛好結束時留在排入中，由下一個回合送出

### `/` 指令

在訊息的任何位置輸入 `/`，列出這個 Agent 可用的 Skill；在開頭另外列出[流程](flows.md#在對話中)與指令。以 ↑↓、Enter 或 Tab 選，一則可以用好幾個。例如 `/code-review src/`、`改好後用 /simplify 整理`。

- **清單**：使用者層級與 plugin 的 Skill、指令 (`~/.uran/claude/`)，Agent 上一個回合回報的 Skill (含 repo 與 Claude Code 內建的)，以及 `/compact`
    - 不列 `user-invocable: false` 的，以及改設定、只適用終端機或自己排程的內建 Skill
- **在開頭**：第一個字是清單上的 `/名稱`，後面沒有提到其他 Skill 時由 claude 展開。這一句自己成為一個回合，不與其他排入的訊息合併，也不在回合進行中交給 Agent
- **在其他位置，或一則用好幾個**：claude 不展開，uran 在訊息後面加一句，請 Agent 以 Skill tool 使用 (最多 10 個)；你的原文不變，畫面上不顯示這一句。主對話轉給 Thread 的訊息也一樣
    - `/` 前面要是空白、中文、標點或括號：路徑、網址、日期與程式碼裡的不算。直接接在中文後面時，打了名稱的第一個字才列出，所以「和/或」不會跳出選單
    - 認得的名稱在輸入框裡有底色，送出後在對話中是標籤
    - `/compact` 與 `disable-model-invocation: true` 的 Skill 只在開頭有效：Agent 不能自己用；寫在它們後面的都是參數。只有名稱的 Skill (專案的) 不知道有沒有這個設定，照樣請 Agent 用，被拒絕時它會告訴你
    - [大廳](lobby.md)沒有選單與標示，但打了名稱同樣有效
- **不在清單上的** (例如 `/clear`)：當成一般文字送出，不執行

### 附加檔案

以輸入框的「+」、貼上或拖曳附加檔案與圖片，Agent 在唯讀的 `/uploads` 以 Read 開啟。只附檔案、不寫文字也可以送出。

- 加入時就讀進瀏覽器的記憶體，之後檔案被修改、搬走或刪除，仍送出加入時的內容。讀不到的 (例如資料夾) 不加入，並說明原因
- 訊息後面附上檔案的路徑、類型與大小；送出後對話中顯示檔名，圖片顯示縮圖，點了放大
- 每個檔案最大 20 MiB，一則最多 10 個。類型不限；圖片只認 PNG、JPEG、WebP、GIF 的檔頭，不看檔名
- 檔名是憑證檔 (例如 `.env`、`id_rsa`) 時拒絕，規則同[交接檔案](../mcp-tools.md#交接檔案)，另含沒有副檔名的 SSH 私鑰。**內容不掃描秘密**
- 檔案屬於對話所在的 Environment：同一個 Environment 的 Agent 都讀得到，其他的讀不到
- 沒送出的檔案一天後刪除；換頁時離開的輸入框不保留附件

### 狀態

| 狀態 | 何時進入 | 可以做 |
|---|---|---|
| `running` | 開始、送出下一句、排入的訊息自動送出、權限詢問回答後 | 停止、排入下一句 |
| `waiting` | 有權限詢問還沒回答 | 允許、拒絕、停止 |
| `idle` | 回合正常結束，或被使用者、[主對話](threads.md#停止)停止；取消封存 | 送出下一句、封存 |
| `review` | Thread 回報待審查後回合正常結束，見 [Thread](threads.md#狀態) | 同 `idle` |
| `failed` | 回合逾時、claude 以非 0 結束或回報錯誤 (原因附它的第一行) | 送出下一句、封存 |
| | daemon 重啟時回合還在執行 (新的 daemon 在開始任何回合之前，停止容器內留下的回合) | |
| `closed` (已封存) | 使用者封存 | 看、取消封存 (回到 `idle`，原本的 `review`、`failed` 不保留) |
| | Agent 被刪除或改名 (之後不能取消封存，同名的新 Agent 也不接手) | |
| | 30 天沒有活動；[大廳](lobby.md)的對話隨話題，7 天 | |

Agent 有 `running`、`waiting` 的對話時，改名、刪除、`uran stop`、`uran down` 都拒絕。

### 權限詢問

Tool 權限的 `ask` 規則，或 `permission_mode` 要詢問的 tool，在 WebUI 由你回答。

| 情況 | 結果 |
|---|---|
| 回合 (含受信任的任務) 遇到詢問 | 對話進入 `waiting`，顯示 tool 名稱與輸入 |
| | 列入[待辦](inbox.md)的「提問」 |
| 允許、拒絕 | 只對這一次呼叫生效 |
| | 要一律允許時修改 Agent 的 Tool 權限 |
| 編輯 `CLAUDE.md`、`.claude/` 的詢問 | 另可選「允許 1 小時」(這個 Agent 的所有對話)、「這段對話都允許」(最多 24 小時)、「永久允許」(所有 Agent，規則改為通知)，見[權限模式](../configuration.md#權限模式) |
| | 之後直接允許的編輯在對話中顯示檔案與依據的規則 |
| Thread 的詢問 | 主對話的 Agent 開放時可以[代你回答](threads.md#代你核准)那一次；你仍可先回答 |
| 10 分鐘沒有回答 | 視為拒絕 |
| 回合被停止、daemon 重啟 | 視為拒絕 |
| 同一個詢問回答第二次 | 409 |
| 不受信任的任務 (立即開始，或接續它留下的對話) 遇到詢問 | 一律拒絕，不詢問 |
| managed-settings 與 Tool 權限的 `deny` | 不詢問，直接拒絕 |
| 同時有好幾個詢問 | 一起列在對話最後，可以逐個回答或「全部允許」，見[一次回答多個](#一次回答多個) |
| 等待中的詢問已有 16 個 | 新的詢問拒絕 |

- 顯示的輸入遮蔽秘密，截到 16 KiB。截斷時標示，並顯示完整輸入的 SHA-256。
- `Write`、`Edit`、`MultiEdit`、`Bash` 依欄位分段顯示：檔案、內容 (或取代與改成)、指令，以原本的換行顯示；其他欄位 (例如 `dangerouslyDisableSandbox`) 以 JSON 逐一列出，不會只藏在「完整輸入」裡。`MultiEdit` 的項目有不認得的欄位、截斷或解析不了時照原樣顯示 JSON。
- 回答以每個詢問的 `request_id` 對應，只能回答一次；稽核另記綁定 hash `sha256(對話 ‖ 回合 ‖ tool ‖ 正規化的輸入)`。

#### 一次回答多個

Agent 可以在一則訊息裡呼叫好幾個 tool。Claude Code 依 tool 決定同時或依序執行：

| 呼叫 | 詢問的方式 | 畫面 |
|---|---|---|
| 唯讀的 (例如 `cat`、WebFetch、唯讀的 MCP tool)、不同 subagent 的 | 同時 | 全部列出，各自倒數 10 分鐘 |
| 會改東西的 (其他 Bash 指令、Write、Edit、一般的 MCP tool) | 依序：前一個執行完才問下一個 | 第一個詢問時，同一批之後的呼叫先列出，標「可以先允許」，沒有倒數 |

- 先列出的只限同一個 tool、同一種風險 (例如編輯一般檔案時不列出編輯 `.claude/` 的)，也不列別的 subagent 的呼叫。
- **先允許**：輪到時，呼叫的 id 與完整輸入都和你看到的相同才套用，不同就重新詢問；只用一次。
    - Agent 不一定會問到它 (規則允許時直接執行)，所以不能先拒絕：要拒絕時等輪到，或停止回合。執行完就不再列出。
    - 不算在等待中的詢問：不列入待辦，主對話也不能代答。
- **全部允許**：只含按下當時列出、輸入完整顯示的詢問，逐個送出，各自綁定內容、各寫一筆稽核。輸入被截斷或收合了一部分 (超過 30 行、4000 字) 的要個別回答。有詢問加入或離開時按鈕暫停 0.5 秒。
- 所有詢問顯示的輸入合計約 96 KiB：超過時等待中的只顯示開頭 (標為截斷)，還沒輪到的不列出。

### 內容

| 事件 | 顯示 |
|---|---|
| 你的文字 | 原文；[GitLab 參照](components.md#gitlab-參照)成為連結；[提到的 Thread](threads.md#對話頁)與[檔案路徑](#檔案)顯示為標籤；訊息下方有[回覆](#回覆某一則)與複製鈕 |
| 主對話給 Thread 的一句、Thread 互傳的 | Markdown，同 Agent 的回覆，標出是誰傳的；其中引用你的話列為「引用你說的話」，維持原文 |
| 系統通知 (喚醒回合的 Thread 狀態) | Thread 的為卡片：頭像、標題、Agent、主機、狀態 (等你回答、請求核准、待審查、回合結束、失敗) 與它說的話，超過 600 字元或 12 行時先收合；點標題在[側欄](#側欄)打開。之後 Agent 的回覆重新標出是誰。標題與 Agent 隨通知存下，讀不到那段 Thread 時仍看得到。不顯示 Thread 的 id 與給 Agent 的原文。其他通知置中 |
| Agent 的文字 | 既有的 markdown 規則，見[資料驗證](validation.md)；另自動連結有 scheme 的 https 網址 (例如 GitLab 的 MR)；[GitLab 參照](components.md#gitlab-參照)成為連結；[提到的 Thread](threads.md#對話頁) 顯示為標籤；[檔案路徑](#檔案)與 [Artifact 的連結](artifacts.md#連結)顯示為標籤，可以打開；訊息下方有[回覆](#回覆某一則)與複製鈕 (複製原文) |
| Agent 只回一個表情，或 80 字以內的單行回覆以常用的反應表情結尾 (前面空一格，例如 `已改好 👍`；清單項目與表格列除外) | 表情標在你最後一則訊息上 (像按讚)；由通知開始的回合標在那個回合最後一張通知上。其餘文字照常顯示 |
| 80 字以內，去掉表情後只剩「收到」「好的」「了解」「已完成」這類沒有資訊的短句 (可多行，表情在哪裡都算；❌、⚠️ 等除外) | 只標表情，不另外顯示一則 |
| tool 呼叫 | 預設隱藏，只顯示執行中的一個；「⋯ → 顯示所有 tool 呼叫」或展開折疊列時顯示名稱、執行時間與輸入 (收合)；折疊列顯示合計，同時執行的不重複算。時間從呼叫到有結果，含等你允許 |
| tool 結果 | 純文字，預設收合；依呼叫的 id 接到呼叫 |
| tool 結果裡的圖片 (截圖) | 標為「Agent 提供的圖片」，隱藏 tool 呼叫時也看得到，見[圖片](#圖片) |
| subagent | 只記錄它的 tool 呼叫與結果，它的文字不當成 Agent 的回覆 |
| 權限詢問與回答 | tool、輸入、允許或拒絕、回答的時間 |
| 回合結束 | 正常結束不顯示；你按「停止」結束的顯示「已由你停止」，主對話停止的顯示「已由主對話停止」；失敗時顯示原因、耗時、用量 |

- 回合進行中，所有訊息的最下面 (與訊息同一欄) 顯示「執行中」或執行中的 tool 與已執行的時間。前面是天王星與繞行衛星的圖示，見[讀取中](components.md)。
- 不保存 Agent 的思考內容。
- 每個事件截到 64 KiB。
- 對話頁以[即時更新](README.md#即時更新)每 3 秒取一次新的事件。訂閱的 `after` 落後最後一筆 50 個以上才前進，不會每來一批就重新連線。
- 最近開過的 8 段對話 (每段 5000 個事件、文字合計約 16 MiB 以內) 留在瀏覽器記憶體：再開時先顯示，只讀之後的事件；登出或 session 失效時清除。
- 開啟對話時從最新的往前讀 2000 個事件 (tool 輸出多時最多 20 頁、約 15 MiB)，全部讀完才顯示；只顯示最後 300 項，按「顯示較早的」每次再往前 300 項。
- 已讀到的都顯示後，按「讀取更早的內容」再往前讀 200 個事件 (最多 10 頁)，正在看的內容位置不變。最舊的紀錄已因大小刪除時，開頭說明更早的內容已刪除；手上的內容之後有一段已刪除，或落後最新的超過 2000 個事件時，重新從最新的讀並捲到最新，不把前後接在一起。
- 一直開著的對話超過 10000 個事件或約 32 MiB 文字時，停在最新的內容才放掉較舊的一半 (你往前讀的另計)，往上看時再讀。
- core 讀事件時以序號二分搜尋檔案中的位置，不從檔頭掃描。

### 建議的回答

[`web.suggest_replies`](../configuration.md#web) 開著時，uran 在你開的對話請 Agent 在回覆最後附上最多 3 個你可能想回的話，顯示在輸入框上方。

- 點了直接送出，已附加的檔案一起送出；送出失敗時建議留著，可以再點
- 輸入框有文字時收起
- Agent 覺得沒有適合的就不附；Thread、任務、流程與排程的對話不附
- 每個最多 200 字；以 `/` 開頭的不收，以免變成指令。格式不對時照原文顯示
- 內容和其他文字一樣先遮蔽秘密

### 回覆某一則

每則你或 Agent 的訊息下方有「回覆」。範例：Agent 問了「要先合併嗎？」，你又問了別的；回覆那一則寫「可以」，它就知道你在回哪一句。

- **你回覆**：輸入框上方顯示正在回覆哪一則，按 ✕ 取消。前端只送那則的序號，內容 (最多 1000 字) 由 core 從對話紀錄複製，接在訊息後面，每行以 `> ` 開頭，並註明是引用、不是新的指示
    - 通知、tool 與[大廳](lobby.md)的對話不能回覆；那則的紀錄已刪除時不送出，並說明原因
    - 主對話以 `quote` 轉給 Thread 的只有你打的字，不含引用
- **Agent 回覆**：一次收到好幾則，或回的不是最新一則時，uran 請 Agent 在訊息開頭標出回哪一則，core 在最近 2000 個事件中找開頭相同的，找不到就不標。只有表情時標在那一則上
    - 只有你開的對話；Thread、任務、流程與排程的對話不標
- **顯示**：引用在訊息上方，點了捲到原本那則
- **開關**：[`web.reply`](../configuration.md#web) 關閉整個功能，`web.agent_reply` 只關 Agent 的標示。關閉後以前的引用仍會顯示

### 對話用量

「⋯ → 對話用量」顯示這段對話自己的用量：token、金額 (估)、Cache hit、最大 context、壓縮次數、時間軸、診斷、依 tool 與 subagent。內容同[用量分析](screens.md#用量分析)的 Session 詳細，打開時才讀。

- 封存的對話、Thread、流程的步驟與遠端控制的對話也有 (遠端的在工具列)。
- 含 subagent，不含這段對話開的 Thread：Thread 是各自的對話，在它的「⋯」看。
- 對話剛開始還沒有回報，或紀錄已刪除 (保留 30 天) 時，顯示沒有用量紀錄。

### 側欄

對話右邊的一塊，以分頁切換，只列有內容的：

| 分頁 | 內容 | 打開的時機 |
|---|---|---|
| Thread | [Thread 清單](threads.md#對話頁)；點了在同一塊看那段對話，左上角回到清單 | 有 Thread 等你處理時自動打開 |
| 背景 | [背景工作](#背景工作) | 你切換 |
| 瀏覽器 | [瀏覽器畫面](#瀏覽器畫面) | 你或 Agent 打開畫面 |
| 檔案 | [檢視](#檢視)的檔案，可以開好幾個 | 點檔案路徑 |
| 待辦 | [待辦](inbox.md) | 按頂列的「待辦」 |

- 標題列最右邊的圖示打開側欄；有 Thread 等你處理時圖示上有一個點。收起或打開後依你的選擇 (存在這個瀏覽器)
- 為了檔案、瀏覽器或待辦才打開的，關閉後回到原本的樣子
- 正在看別的分頁或追認時，Agent 打開瀏覽器只在分頁上加點，不切換
- 寬度依分頁分開記，對話至少留 360 px。窄螢幕蓋滿對話，按左上角或 Esc 回到對話，開著的檔案留著
- 與追認的側欄一次只顯示一個

### 停止與送出

回合進行中而輸入框是空的時，送出的位置是「停止」；開始打字就換回「送出」，這時從「⋯ → 停止」停止。送出後 1 秒內不換成停止，連按兩下不會停掉剛開始的回合。

### 背景工作

[側欄](#側欄)的「背景」列出還在背景執行的指令與執行多久，可以停止。沒有時不顯示。

| 種類 | 列在 | 輸出 |
|---|---|---|
| 這個回合留在背景的指令 | 這段對話 | 不顯示 (由 Claude Code 保存) |
| `uran-bg` 啟動的程式，標「Agent 共用」 | 同一個 Agent 的每段對話 | 最後 10 行，按「更多輸出」顯示最後 500 行，最多 64 KiB |

- 開著對話時每 5 秒更新。讀不到時分頁顯示「背景 ?」，可以重試；已經開著的保留上次的清單
- 停止不另外確認：先送 TERM，5 秒後還在就 KILL，包含它開的子程序，以及離開 `uran-bg` process group 的同名程式。停不了時留在清單並寫原因
- 等著結果的指令是前景的，不列；背景的 subagent 不是指令，也不列
- 指令與輸出由 Agent 產生，先遮蔽秘密，只當文字顯示。Agent 能改寫自己的程序名稱與環境變數，清單只供查看，不是安全邊界

### 遠端控制的對話

遠端控制屬於 Agent，不是一段對話。在 Agent 頁上方的「遠端控制」，或左側清單依 Agent 分群時 Agent 名稱旁的手機圖示，可以開關這個 Agent 的[遠端控制](../cli/agents.md#在-webui-開啟)、看狀態、在 Claude 開啟，並列出最近 3 段遠端的對話。「設定 → [功能](../configuration.md#功能)」沒有開啟時不顯示。

- 左側清單也列出遠端的對話，每個 Agent 最多 10 段，標題前有手機圖示
- 點一段對話 (`#/agents/<Agent>/remote/<對話 id>`) 以同樣的樣式看內容，只能看；要接著聊在 Claude 開啟
- 開著時自動更新。內容來自 Agent 的 session 紀錄，先遮蔽秘密
- 只有這次 daemon 啟動後、這個 Agent 的遠端對話看得到；關閉遠端控制後就看不到
- 只讀紀錄最後的 8 MiB，最多顯示最後 1000 個事件 (合計約 700 KiB)，有更早的時說明

### 圖片

Agent 以 Read 或 MCP tool 讀到的圖片 (例如 Playwright 的截圖) 隨 tool 結果存在主機，在對話中顯示。uran 不會自動依 Agent 給的路徑讀檔，你點[路徑](#檔案)時才讀。Agent 回覆中的 markdown 圖片仍不顯示。

- 預設只顯示寬高與大小，按「顯示圖片」才讀取；「⋯ → 自動顯示圖片」改為捲到時就顯示 (存在這個瀏覽器)。點圖片放大。
- [`web.chat_images`](../configuration.md#web) 關閉時新的圖片不保存，對話中也不列出。
- 類型只看檔頭，不看 Agent 宣告的：PNG、JPEG、WebP、GIF。SVG 與其他格式不保存。

| 上限 | 超過時 |
|---|---|
| 每張 4 MiB、邊長 16384、4000 萬像素 | 不保存，顯示原因 |
| 每個 tool 結果 20 張 | 其他的不保存，顯示原因 |
| 每個 tool 結果的輸出合計 8 MiB (base64 編碼後) | 整個結果不記錄，圖片與原因都不顯示 |
| 每段對話約 64 MiB | 圖片檔滿 32 MiB 時換新的，只留上一個；更早的圖片顯示「圖片已清除」，文字保留 |
| 合計 1 GiB | 每小時檢查，由最久沒有新圖片的對話開始清除，顯示「圖片已清除」；文字保留 |

### 檔案

對話中的檔案路徑顯示成標籤，只寫檔名與行號，例如 `login.ts:39`；同一則訊息有同名的檔案時加上一層資料夾。滑過看完整路徑，並可複製。Agent 的回覆、你的訊息、主對話裡 Thread 的回覆與[對話大廳](lobby.md)都一樣。

| 寫法 | 認得的 |
|---|---|
| 行內程式碼、markdown 連結 | 絕對路徑，以及副檔名常見的相對路徑，例如 `src/a.ts:12`、`README.md`。`console.log`、`Node.js` 這類不算 |
| 一般文字 | 只有絕對路徑 |

- 絕對路徑只認 `/workspace`、`/handoff`、`/uploads`、`/tmp` 之下的。路徑含空白、在程式碼區塊或指令裡時照原文。
- 相對路徑依序在 Agent 的資料夾與它登記的 repo 找，都沒有時再找資料夾下一層的專案。找到好幾個時由你選。

HTML 檔點了以 [Artifact 的 Modal](artifacts.md#modal) 打開，其他的在側欄[檢視](#檢視)。

#### 還在不在

- 確定不存在的路徑照原文，不能點，滑過時說明「找不到這個檔案」。
- 畫面上的路徑一起查，一次最多 50 個；回合結束、回到這個分頁時重查。
- 不確定時照舊可以點：容器沒有在執行、連不上那台主機，或在可以檢視的位置之外。
- 只在 Agent 的容器內看名稱在不在，不打開檔案。

#### 檢視

點路徑時，文字、程式碼與 Markdown 在[側欄](#側欄)的「檔案」顯示，可以放大到整個視窗。開好幾個時在上方切換。

- 程式碼依語言上色；路徑帶行號 (`:12`、`:12-20`、`#L12-L20`) 時標示並捲到那幾行。
- Markdown 預設顯示預覽，可以切換原始碼。
- 只能看，要修改時按「用 … 開啟」。內容超過約 768 KiB 時只顯示前面一段。
- 文字中 uran 保存的秘密換成 `[secret]`。

core 在 Agent 的容器內以 agent 的身分讀檔，先確認實際的位置才開檔，再依開著的檔案的路徑判斷能不能讀，換成 symlink 也繞不過。檢視不寫稽核，內容也不存進對話。

#### 用電腦上的 App 開啟

圖片、PDF 等不是文字的檔案，點了直接在執行 WebUI 的電腦上開。文字檔在檢視的右上角按「用 … 開啟」，下拉選單可以改在 Finder 顯示位置。手機只能檢視與複製。

| 檔案 | macOS 開啟的方式 |
|---|---|
| 文字 | 設定的 [`web.text_app`](../configuration.md#web)，例如 Zed；沒有設定時用系統預設的文字編輯器 |
| PNG、JPEG、WebP、GIF、PDF | 「預覽程式」 |
| 其他，含編輯器的專案檔 (例如 `.code-workspace`) | 只在 Finder 標出位置。沒有設定 `web.text_app` 時，HTML 與 RTF 也是 |

- App 固定是這幾個，不由系統依檔案類型選，因為檔案是 Agent 寫的，交給系統可能會執行內容。
- Linux 只打開檔案所在的資料夾。
- [其他主機](../hosts.md)的檔案，與 `/tmp`、`/handoff`、`/uploads` 的檔案，先抓一份唯讀副本再開，改了不會寫回去。副本存在 `~/.uran/state/opened/`，每份最多 20 MiB，留 24 小時、最多 50 份。副本的內容不遮蔽。

#### 不能開的

檢視與開啟都套用：

| 情形 | 結果 |
|---|---|
| 實際位置在上面四個目錄以外，例如 `/secrets`、agent home | 不開 |
| 路徑中有憑證、環境變數、私鑰的檔名 (同[附加檔案](#附加檔案)) 或 `.git` | 不開 |
| 要在容器內讀，而 Environment 的容器沒有在執行 | 說明原因，不會啟動它 |

#### 貼上電腦上的路徑

- 你的訊息中，這台 workspace 內的路徑在送出時換成 Agent 看得到的，例如 `/Users/me/uran-workspace/main/a.ts` 換成 `/workspace/main/a.ts`。也認得 `~/` 與 `file://` 開頭的。其他路徑照原文。
- 在其他主機的對話貼上 Mac 的路徑時，輸入框上方提醒那台讀不到，並可「改成附加檔案」。

### Agent 用瀏覽器查資料

Agent 以 `uran-browser` 直接開網站、點選、輸入與讀內容，不必寫腳本。要先安裝 1.60 以上的 Playwright [環境元件](../architecture.md#環境元件)；沒有時 Agent 會申請。

- **對話中的「瀏覽器 Live」**：Agent 用瀏覽器時，對話裡出現一張小卡片，有即時畫面與網址。點它打開[瀏覽器畫面](#瀏覽器畫面)
    - 只有最新的一張是即時的，捲到看得見時才讀取
    - 用完後收成一行，展開可看它開過的網址 (最多 50 個，不含參數)；畫面不留
    - 只認 `uran-browser` 與 `show_browser`。用自己的腳本開瀏覽器時，從「⋯ → 瀏覽器畫面」看
    - `agent.browser_view` 為 `false` 時沒有即時畫面，用完後才列出網址
- **範圍**：每個回合一個瀏覽器，回合結束時關閉，登入狀態不保留
- **連線**：同 Agent 的其他程式，只連得到[允許的網域](../configuration.md#environmentsnetwork)。擋下時 Agent 提議加入，你同意後才放行
- **確認真人、登入**：Agent 請你[接手](#接手瀏覽器)，不繞過
- **讀到的內容**：當成網頁做[工具結果的掃描](../security.md#工具結果的掃描)
- **關閉**：Agent 頁的「用瀏覽器查資料」([`browse`](../configuration.md#agents名稱))

### 瀏覽器畫面

「⋯ → 瀏覽器畫面」顯示這段對話的 Agent 正在用的 Chromium。平常只能看，要操作時[接手](#接手瀏覽器)。預設不開；你要求看畫面時，Agent 也能以 [`show_browser`](../mcp-tools.md#thread) 打開，你關閉後同一次呼叫不會再打開。關閉、換到別的對話或分頁在背景時就停止讀取。不需要時以 [`agent.browser_view`](../configuration.md#agent-容器) 關掉整個功能。

- 位置：預設在[側欄](#側欄)的分頁，標題列的按鈕可換到對話上方，選擇存在這個瀏覽器。側欄的寬度與上方的高度都能[拖曳調整](components.md#共用元件)。
    - 側欄收起或在看別的分頁時停止讀取，接手中除外。
    - 追認的側欄開著、窄螢幕，與側欄裡的 Thread，固定在上方。
- 以 Playwright 啟動、使用[環境元件](../architecture.md#環境元件)的 Chromium 的都看得到：腳本、`playwright test`、Python、Playwright MCP，不必改專案。自己下載的瀏覽器、Firefox、WebKit 看不到。
- 預設顯示最後開的分頁。開著兩個以上時可以選要看哪一個，選了就停在那一頁，直到它關閉或你選「最新」。最多列 20 個。同一段對話開在兩個視窗時，選的分頁相同。瀏覽器關閉後留著最後一張，下一個開了就接著顯示。
- 只看這個回合 (或最近一個回合) 開的瀏覽器，不含同一個 Environment 的其他對話。
- 標題標出「瀏覽器 Live」，瀏覽器關閉後改為「已關閉」。下方是目前的網址，網域加粗，可以複製。
- 網址的參數由 core 去掉，不送到瀏覽器。畫面不存檔，也不寫進對話；畫面裡的秘密不遮蔽。

```text
WebUI ──GET /api/chats/browser──▶ core ──exec -i──▶ browser-view.cjs ──DevTools (容器內 127.0.0.1)──▶ Chromium
        每 150 ms 問一次最新的一張        10 秒沒有人看就結束
```

元件的 Chromium 由 `chromium-view.sh` 啟動，多開一個只聽容器內 `127.0.0.1`、隨機 port 的 DevTools 連線 (只在由 Playwright 啟動時；「轉送」的 port 清單不列)，見[已知風險](../security.md#已知風險)。同時最多看 4 段對話。

[專案網站](artifacts.md#專案網站)用同一套畫面，但瀏覽器由 uran 啟動，與 Agent 的分開。

### 標註畫面

按畫面上的「標註」，在當時的那一張指出位置給 Agent 看。工具有選元素、方框、箭頭與畫筆，每個標記有編號，可以各寫一句話。與專案網站共用，細節見[標註](artifacts.md#標註)。

- Ctrl+Z (⌘Z) 或「復原」去掉最後一個標記；關閉就不保留。
- 按「加入對話」後，圖片成為輸入框的[附加檔案](#附加檔案)，文字補上是哪一頁 (網址不含參數) 與每個標記的說明。你補完要說的再送出。
- 圖片在瀏覽器產生，送出時才上傳。畫面裡的秘密不遮蔽。
- 對話已封存時不能標註。

### 接手瀏覽器

遇到登入、驗證碼時，按畫面上的「接手」由你操作，做完按「交還」，Agent 接著做。每次接手都先提醒風險。Agent 需要你時會打開畫面請你接手。

- 接手中，操作這個瀏覽器的 Playwright 程式暫停，Agent 送不出操作。它啟動的其他程式照常執行。
    - 開新的分頁或跨網站的 iframe (例如驗證碼) 時，要由 Playwright 處理才載入，所以讓它執行 0.2 秒。這段時間 Agent 可能送出操作。
    - 腳本以 `page.route` 攔截請求時，頁面要到交還後才載入。
- 可以點、拖曳、捲動、打字 (含中文輸入法) 與貼上；觸控為點與捲動。Ctrl+A 以外的快速鍵不送到頁面。按 F6 從頁面移到「交還」。
- 看不到頁面以外的東西：`<select>` 的選單以方向鍵選，檔案選擇與 `alert` 之類的對話框要交還後由 Agent 處理。
- 關閉畫面、瀏覽器關閉、開始新的回合，或 10 秒沒有讀取畫面 (例如關掉網頁) 時自動交還。切到別的瀏覽器分頁拿驗證碼不會交還；離開 5 分鐘以上時，瀏覽器會放慢背景分頁，可能因此交還。
- 接手太久時，Agent 正在執行的指令可能逾時，瀏覽器跟著關閉。等待的腳本以 `uran-bg` 執行就不受影響；閒置的背景工作在接手時也不清理。
- 不是由 Playwright 啟動，或找不到啟動它的程式時，不能接手。

你的滑鼠與鍵盤直接送進瀏覽器，不寫進對話、稽核與 log；稽核只記接手與交還。交還後 Agent 讀得到頁面與你輸入的內容，見[已知風險](../security.md#已知風險)。

### 標題

- 新對話的標題先用第一句 (最多 200 字元)。
- 新對話的提示要 Agent 以 MCP tool [`set_title`](../mcp-tools.md#thread) 命名一次 (30 字元內、你的語言，和第一個 tool 呼叫並行)。
- 你可以在對話頁的「⋯ → 改名」或左側清單每列的「⋯」改名 (`POST /api/chats/rename`，1–200 字元、一行)；改過後 Agent 的 `set_title` 不再覆蓋 (`chats.title_by`：`auto`、`agent`、`user`)。
- 標題遮蔽秘密，換掉看不見的字元。

### 計畫

Agent 以 Claude Code 的 Task 工具列出的步驟與狀態，WebUI 顯示為進度。Thread 的提示詞要求動手前先列計畫、做完一項就更新 (提示詞層級的要求，不擋其他 tool)。Task 工具由 managed-settings 打開；Agent 的 [`disabled_tools`](../configuration.md) 關掉它們時沒有進度。

- **來源**：core 讀 claude 的輸出時追蹤 Agent 的 tool 呼叫，存在 `chats.plan`
    - `TodoWrite`：整份清單取代
    - `TaskCreate`：新增一項，編號取自結果的 `#N`；建立失敗或結果沒有編號時移除。改用 `TaskCreate` 時，先前 `TodoWrite` 的清單清除
    - `TaskUpdate`：依編號改狀態 (`pending`、`in_progress`、`completed`) 或文字；`deleted` 移除
    - 跨回合保留 (Task 的編號接續)；只看 Agent 的訊息，使用者的訊息與 tool 結果中的同名內容不算
- **上限**：最多 50 項，每項 200 個字元；文字遮蔽秘密、換掉看不見的字元、合併空白
- **顯示**：純文字；列出項目時為勾選清單：完成的打勾加刪除線、進行中的轉圈 (減少動態時不轉；回合結束後仍沒標完成的改為虛線圈，標「未標完成」，因為不知道做完沒)、未開始的空心圈，狀態以文字給螢幕閱讀器
    - 對話頁：標題列下方為完成數、進度條與進行中的第一項，點了列出所有項目
    - 主對話中的 Thread 卡片：勾選清單，執行中的 Thread 預設展開，其他收起只顯示「n/m」
    - Thread 面板的卡片：頭像外框為進度環 (完成比例) 與「n/m」；只列進行中的那一項與「還有 n 項 · 展開」
    - 左側導覽與全部對話的列：頭像外框為進度環，完成數在 title 與螢幕閱讀器
    - 對話清單 (`chats.list`) 與已封存的 Thread 只帶進度，不帶項目；未封存的 Thread (`chats.threads`) 與事件頁帶項目
- **提醒**：[`web.step_reminder`](../configuration.md#web) 開著時 (預設)，上一回合有步驟沒標完成，就在你或主對話的下一則訊息後面附一句，請 Agent 更新
    - 只帶編號與數量；步驟沒有再變動時只附一次
    - `/名稱`、喚醒與通知的回合不附；畫面上不顯示這一句
- 只供顯示，不影響權限、狀態與任務

## 介面

### 前端 API

| Method 與路徑 | 用途 |
|---|---|
| `GET /api/chats?status=open\|all` | 對話清單：id、Agent、任務、來源、狀態、最後活動；最近有活動的 200 段，還有更舊的時 `truncated` (以 `!` 標示，較舊的以網址開啟)；`runs` 為還沒結束的[流程](flows.md#對話清單) |
| `GET /api/chats/events?id=&after=&before=` | `before` 空白：`after` 之後的事件，一次最多 200 筆、合計約 768 KiB (至少一筆)；還有更多時 `more`，以最後一筆的 `seq` 接著讀 |
| | 有 `before`：`after` 之後、`before` 之前最新的事件，上限相同；前面還有時 `more`，以第一筆的 `seq` 當 `before` 往前讀 |
| `POST /api/chats/start` | 開始：`{agent, text, files?, model?, effort?, request?}` (`model`、`effort` 省略為 Agent 的設定)，或 `{agent, task_id, chat_id?}`；回 `{id}` |
| `POST /api/chats/send` | 下一句：`{id, text, files?, now?, request?, reply?, artifact?}`，`text` 與 `files` 至少一個，`reply` 是[回覆的那一則](#回覆某一則)的 `seq`，`artifact` 見 [Artifact](artifacts.md#前端-api)；回合進行中或等配額重置時排入 (最多 5 則)，見[回合進行中的訊息](#回合進行中的訊息) (等配額時接在續跑的固定訊息後面) |
| `POST /api/chats/resume_now` | 等配額重置的對話立即續跑：`{id}` (見[配額用完後續跑](../tasks.md#配額用完後續跑)) |
| `POST /api/chats/resume_cancel` | 取消配額重置後的續跑：`{id}` |
| `POST /api/chats/unqueue` | 取消排入：`{id, queue_id}` |
| `POST /api/chats/unsend` | 取消[等其他主機連上](../hosts.md#指揮)才送的工作：`{id, work}`，已送出時回 409 |
| `POST /api/chats/send-now` | 立即送出排入的一則：`{id, queue_id}`；沒有進行中的回合、訊息已送出或不是你的時 409 |
| `GET /api/chats/commands?agent=` | 可用的 [`/名稱`](#-指令)：`{commands: [{name, description?, hint?, start_only?}]}` |
| `POST /api/chats/upload` | 附加檔案，一段最多 512 KiB (base64)：第一段 `{agent, name, bytes, offset: 0, data}`，之後 `{id, offset, data}`，`offset` 要等於已收到的長度；回 `{id, …}` |
| `GET /api/chats/upload-part?id=&part=` | 附加的圖片的第 `part` 段，格式同下面的 `image`；不是圖片時拒絕 |
| `POST /api/chats/stop` | 停止回合：`{id}` |
| `POST /api/chats/close` | 封存：`{id}` |
| `POST /api/chats/rename` | 改標題：`{id, title}`；`title` 同任務標題 (1–200 字元、一行、沒有控制與 bidi 字元、NFC)；對話不存在時 409 |
| `POST /api/chats/model` | 改之後的回合用的模型與思考深度：`{id, model?, effort?}`；至少一個，省略為不變，`null` 為 Agent 的設定 |
| `POST /api/chats/reopen` | 取消封存：`{id}`；Thread 的任務已結束時一併[重新開啟](../tasks.md#重新開啟)；Agent 已不在設定中或曾被刪除、改名，Thread 的主對話已封存，未封存的對話已達 200 段、Thread 的主對話未封存的 Thread 已達 `max_threads` 段，同一個 MR、Issue 已有其他進行中的任務時 409 |
| `POST /api/chats/permit` | 回答權限詢問：`{id, request_id, allow, grant?}`；`grant` 為 `hour` (1 小時)、`chat` (這段對話)、`always` (改為通知，放寬)，只限可以暫時或永久允許的詢問 |
| `GET /api/chats/diff?id=&repo=` | Agent 登記的 repo 相對 `HEAD` 的 diff (core 在容器內以 agent 身分執行 `git diff`，關閉 fsmonitor、hooks、external diff、textconv，不讀全域的 gitattributes；輸出 2 MiB、15 秒；遮蔽秘密)；回覆只放得下約 768 KiB，超過時留下前面完整的行並標 `truncated`。對話頁目前不顯示 |
| `GET /api/chats/image?id=&seq=&n=&part=` | 事件 `seq` 的第 `n` 張圖片的第 `part` 段 (都從 0；一段 512 KiB)：`{mime, data, parts}`；已清除時 `parts` 為 0 |
| `GET /api/chats/file?id=&path=` | 檢視[檔案](#檢視)：`{state, path, host_path, bytes, text, truncated, matches, app}`；`state` 為 `text`、`other` (不是文字)、`folder`、`many`、`missing`、`refused`、`stopped`。`matches` 為同名的檔案，最多 20 個；`app` 為這台用哪個 App 開文字檔 |
| `POST /api/chats/files` | [路徑還在不在](#還在不在)：`{id, paths}`，`paths` 1 到 50 個；回 `{there}`，順序相同，`true`、`false`，不確定時 `null` |
| `POST /api/chats/file-open` | [用電腦上的 App 開啟](#用電腦上的-app-開啟) `{id, path, reveal}`，`reveal` 只標出位置；回 `{state, copy, matches}`，`state` 為 `opened`、`revealed`、`missing`、`refused`、`folder`、`many`、`large`、`stopped`、`noapp` (設定的 App 沒有安裝) |
| `GET /api/chats/jobs?id=` | [背景工作](#背景工作)：`{jobs: [{name?, pid, start, command, seconds}]}`，先開始的在前，最多 30 個；有 `name` 的是 `uran-bg`。`start` 是程序的開始時間 (clock tick) |
| `GET /api/chats/job-log?id=&name=&lines=` | `uran-bg` 的最後 `lines` 行 (1–500)：`{text, more}`；不在這段對話的清單上時 409 |
| `POST /api/chats/job-stop` | 停止：`{id, name?, pid, start}`，與現在的清單完全相同才停，否則 409 |
| `GET /api/chats/browser?id=&after=&tab=` | 瀏覽器最新的畫面：`{seq, open, tabs: [{id, url, title}], shown, picked, held, holdable, width, height, data}`；`after` 是手上畫面的 `seq` (沒有時為 1)，沒有新的時 `data` 為 `null`。`tab` 平常為空，換分頁時帶一次：分頁的 `id` 或 `latest`。網址不含參數。只收寬高 4096 以內的 JPEG |
| `POST /api/chats/browser/hold` | 接手或交還：`{id, hold}`；要先打開畫面。實際的狀態看 `held` |
| `POST /api/chats/browser/input` | 接手時的操作：`{id, tab, events}`，1–64 個。`tab` 不是畫面上的分頁時不做。座標為畫面寬高的萬分比 (0–10000)：`{type: move, x, y}`、`{type: down\|up, x, y, count}`、`{type: wheel, x, y, dx, dy}`、`{type: key, key, shift, ctrl}` (只限固定的按鍵)、`{type: text, text}` (最多 2000 字) |
| `GET /api/chats/threads?id=` | 主對話的 Thread，見 [Thread](threads.md#前端-api) |

`/api/chats`、`/api/chats/events`、`/api/chats/jobs`、`/api/chats/job-log` 可以訂閱。

| 欄位 | 規則 |
|---|---|
| `text` | 1 到 64 KiB，不全是空白，NFC |
| | 可換行與 tab，無其他看不見的字元 |
| `files` | 上傳完成的 id，最多 10 個，不重複 |
| `name` (上傳) | 1 到 200 bytes 的檔名，無路徑，規則見[資料驗證](validation.md) |
| `id`、`chat_id`、`request_id` | 小寫的 UUID |
| `after` | 0 到 2^53−1 |
| `before` | 空白，或 1 到 2^53−1；2^53−1 表示從最新的開始 |
| `model` | 格式同 Agent 的 [`model`](../configuration.md#agents名稱) |
| `effort` | `low`、`medium`、`high`、`xhigh`、`max` |
| `repo` | 這個 Agent 登記的路徑，1 到 1024 bytes |
| `seq` | 1 到 2^53−1 |
| `n`、`part` | 0 到 99 |

### op

`chats.list`、`chats.events`、`chats.start`、`chats.send`、`chats.stop`、`chats.unqueue`、`chats.send_now`、`chats.commands`、`chats.upload`、`chats.upload_read`、`chats.close`、`chats.reopen`、`chats.rename`、`chats.model`、`chats.permit`、`chats.diff`、`chats.image`、`chats.file`、`chats.files`、`chats.file_open`、`chats.jobs`、`chats.job_log`、`chats.job_stop`、`chats.browser`、`chats.browser_hold`、`chats.browser_input`、`chats.threads`，另有 [Artifact 與專案網站的 op](artifacts.md#op)。`chats.start`、`chats.send` 與接手 (`chats.browser_hold`) 屬於放寬的操作。

### CLI

`uran chat list|show <id>|stop <id>`，見 [CLI](../cli/tasks.md#uran-chat)。

### 稽核

| 事件 | 內容 |
|---|---|
| `chat`，`action: start`、`send` | Agent、對話 id、任務、文字的 SHA-256、附加檔案的 id，不記文字；`start` 另記指定的模型與 effort |
| `chat`，`action: send_now` | 立即送出：Agent、對話 id、`queue_id`、文字的 SHA-256 |
| `chat`，`action: upload` | 附加檔案：id、Agent、檔名、大小、SHA-256，寫不進去就不收 |
| `chat`，`action: model` | 對話 id、改成的模型、effort (`null` 為 Agent 的設定) |
| `chat`，`action: stop`、`close`、`reopen` | 對話 id |
| `chat`，`action: job_stop` | 停止背景工作：對話 id、`uran-bg` 的名稱、遮蔽後的指令 |
| `chat`，`action: file_open` | 在電腦上開檔：對話 id、路徑、主機、是不是副本，寫不進去就不開 |
| `chat`，`action: rename` | 對話 id、標題的 SHA-256 |
| `chat`，`action: title`，`via: agent` | Agent 以 `set_title` 命名：對話 id、標題的 SHA-256 |
| `chat`，`action: browser`，`via: agent` | Agent 以 `show_browser` 打開瀏覽器畫面：對話 id |
| `chat`，`action: browser_hold` | 接手瀏覽器：對話 id、`site` (`true` 為專案網站) |
| `chat`，`action: browser_return`，沒有 `actor` | 交還，或自動交還：對話 id、`site` |
| `chat`，`action: permit` | 對話 id、`request_id`、tool 名稱、`allow`、`input_sha256` (完整輸入的 SHA-256，畫面顯示的同一個值)、`bind_sha256` (綁定 hash)；Agent 還沒問到就先允許的另記 `early: true` |
| `chat`，`action: permit_expired` | 逾時視為拒絕的詢問：對話 id、tool 名稱、`input_sha256` |

都帶 `via: web`、`actor`，先寫入，寫不進去就不執行。`start`、`send`、`browser_hold` 與允許的 `permit` 記 `loosening: true`。

## 設定與資料

| 資料 | 位置 | 說明 |
|---|---|---|
| 對話紀錄 | `~/.uran/state/chats/` | 目前的 `<id>.jsonl`，與換下來的 `<id>.<最後的序號>.jsonl`，權限 0600 |
| | | 存入前遮蔽秘密 |
| 圖片 | `~/.uran/state/chats/` | 目前的 `<id>.images`，與換下來的 `<id>.old.images`，權限 0600；隨對話刪除 |
| | | 不能遮蔽秘密 |
| 附加的檔案 | `~/.uran/uploads/<Environment 的編號>/<id>/` | 權限 0700、0600；隨對話刪除；合計 1 GiB，滿了先刪 Agent 從 GitLab 讀來的圖片，再刪 10 分鐘以上沒送出的與已封存對話的，再滿就拒絕上傳 |
| | | 不能遮蔽秘密 |
| claude 的對話歷史 | agent home | agent 可寫，接續時由 claude 讀取 |
| 計畫 | `state/tasks.db` 的 `chats.plan` | JSON，最多 50 項 |

| 上限 | 超過時 |
|---|---|
| 單一紀錄檔 16 MiB | 下一次寫入時換新的檔案，回合與對話不中斷；0.6.1 以前因大小不能再送出的對話，升級後可以接著用 |
| 每段對話約 256 MiB | 換檔時刪除這段對話最舊的紀錄檔，每次約 16 MiB |
| 合計 2 GiB | 先刪除封存過 30 天的對話；仍超過時由紀錄最多的對話開始，刪除它最舊的紀錄檔 (換下來的)；仍超過時依最後活動刪除最舊的 `closed` 對話；仍超過時刪除最舊的 `idle`、`review`、`failed` 對話 (回合進行中的不刪) |
| 封存後 30 天 | 刪除 (30 天沒有活動而封存的，從封存時起算；在[盯 MR](schedules.md#盯-mr) 的不封存：最後活動後 60 天) |
| 刪除的對話 | 任務回合紀錄的對話一併清除；Thread 還沒結束的任務依封存的規則結束 (結果為 `the thread was deleted by cleanup`) |
| 在 WebUI 開始的未封存對話 200 段 | 開始新對話、取消封存時 409 (任務回合的對話不算) |

## 限制

- Agent 正在產生文字、之後不再用 tool 時，一般送出的訊息要等回合結束；要它立刻看到請用「立即送出」。
- 附加的檔案與讀圖同樣計入 Agent 的用量。
- 在終端機以 `uran agent` 開的 session 不是對話，不出現在對話頁。
- 只有編輯 `CLAUDE.md`、`.claude/` 的詢問可以持續允許 (見[權限詢問](#權限詢問))，其他的只對這一次生效。
- 遮蔽只認得 uran 保存的秘密。Agent 印出的其他秘密，例如 repo 內的 `.env`，會原樣存檔與顯示。圖片裡的秘密一律不遮蔽。
- Agent 可以改寫 agent home 內的對話歷史，下一回合接續的內容可能與主機保存的紀錄不同。
- Agent 直接呼叫權限詢問的 tool 時，你會看到一個詢問，但回答不會讓任何 tool 被允許。
- titania 被攻破時的影響見[已知風險](../security.md#已知風險)。

## 實作位置

- `core/src/commands/`：對話的啟動、接續與紀錄在 daemon，op 在 `web` 一系列模組
- `moons/miranda`：權限詢問的 tool
- `moons/titania`：`web/` 的對話頁、`proto/` 的驗證

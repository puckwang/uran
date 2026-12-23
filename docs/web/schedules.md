# 排程

讓 Agent 在之後的時間工作。有兩種，都由 core daemon 執行：

| | 定期排程 | 稍後喚醒 |
|---|---|---|
| 用途 | 每天、每週要做的事 | 對話或 Thread 等 pipeline、部署、回覆 |
| 誰建立 | 你 (WebUI、CLI)，或 Agent 提出、你啟用 | Agent 在回合中以 MCP tool 設定 |
| 到時間 | 開一段新對話 (可改為接續上一段) | 在原本的對話開一個喚醒回合 |
| 次數 | 依 cron 重複 | 一次 |

範例：你在「排程」頁新增「晨間 MR 檢查」，平日 09:00 交給 `reviewer`。`reviewer` 看到 `team/app!42` 的 pipeline 還在跑，設定 10 分鐘後喚醒，回合就結束；10 分鐘後同一段對話自動繼續。

## 運作原理

等待期間沒有 claude 程序在執行。排程存在 `tasks.db`，daemon 重啟後照常。

```mermaid
sequenceDiagram
  participant A as 對話 (reviewer)
  participant D as core daemon
  participant DB as tasks.db
  Note over D: 平日 09:00
  D->>DB: 到期：算出下一次，寫入後才開始
  D->>A: 新對話的第一個回合
  A->>D: schedule(wake, 10 分鐘, 「看 !42 的 pipeline」)
  D->>DB: 寫入喚醒
  A-->>D: 回合結束
  Note over D: 10 分鐘後
  D->>A: 喚醒回合，附上那段文字
```

- 只有 daemon 執行中、主機沒有睡眠時會觸發；uran 不會叫醒主機

## 定期排程

### 時間

- 5 欄的 cron：分、時、日、月、星期，以空白分隔
    - 可用數字、`*`、`a-b`、`*/n`、`a-b/n` 與逗號清單；沒有名稱 (`MON`) 與 `@daily`
    - 星期 0 與 7 都是星期日；日與星期都有限制時，符合其中一個就執行
    - 永遠不會到的日期 (例如 2 月 30 日) 拒絕
- 時間是主機的當地時間；主機的時區改變後，下一次照新的時區
- 讀不到主機時區時不執行，也不能新增

### 執行

- **對話**：預設每次開新對話，標題是排程的名稱；最近 3 段留著，更舊的自動封存；你說過話或取消封存過、還在執行、還有事 (例如等待中的喚醒、等你審查的 Thread) 的不封存
    - 「接續上一次的對話」：送進同一段對話；那段已封存、刪除、換了 Environment 或到達 64 MiB 時開新的
- **權限**：與你開的對話相同，依 Agent 的 Tool 權限；權限詢問由你回答，10 分鐘沒回答視為拒絕
- **內容**：Agent 會看到這是排程開始的回合與排程的名稱；Agent 寫的排程會標明不是你寫的
- **上一次還在執行或等你回答**：略過這一次並記下；接續同一段對話時，上一次請求的核准還沒決定也略過。進行中的那次照常顯示結果、計算失敗
- **同時執行**：所有定期排程合計最多 4 個，其他的等有空位再開始

### 錯過

daemon 看到時已晚了超過 10 分鐘 (主機睡眠、daemon 沒有執行) 算錯過；等空位或等容器啟動不算：

- 「錯過時補跑一次」開著 (預設)：恢復後補跑一次，錯過多次也只跑一次
- 關閉：不執行，記為「錯過」，等下一次

### 狀態

| 狀態 | 何時進入 | 到時間時 |
|---|---|---|
| 啟用中 `active` | 你新增；你啟用；Agent 建立而 [`permissions.schedule`](../configuration.md#權限模式) 為 `notify`、`silent` | 執行 |
| 等你啟用 `proposed` | Agent 建立，`permissions.schedule` 為 `ask` (預設)；由排程開始的對話 (含它的 Thread) 建立的一律是 | 不執行 |
| 已暫停 `paused` | 你暫停；連續失敗 3 次 (通知你)；Agent 被刪除 (等你啟用的維持) 或不在設定裡 | 不執行 |

- 失敗：開始不了，或回合失敗。之後等下一次，不立即重試；成功一次後重新計算
- Agent 提出的，啟用前先列出時間、對話與完整內容 (CLI 列在 `uran schedule list`)
- 立即執行：啟用中與已暫停的都可以，不影響下一次的時間
- Agent 改名時排程跟著改

## 稍後喚醒

- **設定**：`minutes` 為 1 到 10080 (7 天)，加上到時候要看的文字
- **送達**：同 [Thread 的喚醒](threads.md#喚醒)：回合進行中時等它結束；與 Thread 的通知合併成一個回合；計入每段對話每小時 12 個喚醒回合的上限
- **等核准**：上一個回合請求的核准還沒決定時先等著；決定後先[自動接續](chats.md)，之後才喚醒。這時「立即喚醒」回錯誤並說明原因
- **次數**：你沒有回覆的期間，整棵 Thread 樹最多設 [`web.self_wakes`](../configuration.md#web) 次 (預設 20)；你在樹中任一段對話送出訊息後重新計算
    - 每段對話最多 5 個等待中
- **開始不了**：5 分鐘後再試，3 次都不行就取消，在對話與核准頁通知你；對話已達 64 MiB 時直接取消並通知
- **Thread**：有等待中的喚醒時，回合結束不通知主對話 (還沒做完)；喚醒被取消或沒有下一個時才通知。等你回答、還有核准等你決定 (喚醒也等著)、回報 `blocked` 照常通知
- 停止回合不會取消喚醒；封存或刪除對話會
- WebUI 對話關閉 Claude Code 內建的 `CronCreate`、`CronDelete`、`CronList`、`ScheduleWakeup`：回合結束後程序就不在，約了也不會觸發。`uran agent` 的終端機 session 不受影響

## 介面

### 排程頁

`#/schedules`，左側導覽「排程」。

- 清單：名稱、Agent、時間、狀態、下一次、上一次 (結果連到那次的對話，沒有執行或失敗時附原因；沒有開始的不連結)；等你啟用的在最前面
- 操作：啟用、暫停、立即執行、刪除 (先確認)；點名稱修改
- 新增與修改：名稱、Agent、頻率 (每小時、每天、週一到週五、每週、自訂 cron)、內容、開新對話或接續、錯過時補跑

### 對話頁

- 等待中的喚醒列在輸入框上方：時間與標題，可立即喚醒、取消
- 由排程或喚醒開始的回合，以一行系統通知標示

### 前端 API

| Method 與路徑 | 用途 |
|---|---|
| `GET /api/schedules` | 所有定期排程與等待中的喚醒；可以訂閱 |
| `POST /api/schedules/save` | 新增或修改 (帶 `id`)：`{id?, agent, title, text, cron, same_chat, catch_up}` |
| `POST /api/schedules/act` | `{id, action}`；`action` 為 `pause`、`resume`、`run`、`remove`；喚醒只能 `run`、`remove` |

| 欄位 | 規則 |
|---|---|
| `id` | 正整數 |
| `agent` | Agent 名稱，要存在 |
| `title` | 同任務標題 |
| `text` | 1 到 8 KiB，不全是空白，字元規則同對話的 `text` |
| `cron` | 見[時間](#時間)，最多 120 bytes |
| `same_chat`、`catch_up` | 布林，必填 |

op：`schedules.list`、`schedules.save`、`schedules.act`。

### MCP tool 與 CLI

- Agent：[`schedule`](../mcp-tools.md#排程)
- 終端機：[`uran schedule`](../cli/tasks.md#uran-schedule)

### 稽核

事件 `schedule`，先寫入，寫不進去就不執行。

| `action` | 內容 |
|---|---|
| `add`、`edit` | Agent、cron、內容的 SHA-256 與 bytes，不記內容；`loosening: true` |
| `pause`、`resume`、`run`、`remove` | 排程的 id、Agent、對話；`resume`、`run` 記 `loosening: true` |
| `wake` | Agent 設定喚醒：對話、分鐘數、內容的 SHA-256 |
| `run`，`via: daemon` | 到時間開始的回合：排程、Agent、對話、是否 Agent 寫的；`loosening: true` |
| `archive`，`via: daemon` | 自動封存較舊的對話 |

喚醒回合開始時記 `chat`，`action: wake`，`self` 為其中 Agent 自己設的數量，`peers` 為附上的其他 Thread 的訊息數。

## 上限

| 項目 | 上限 | 超過時 |
|---|---|---|
| 定期排程 | 30 個 | 拒絕新增 |
| 每個 Agent 自己建立的 | 5 個，間隔至少 15 分鐘 | 拒絕 |
| 同時執行的定期排程 | 4 個 | 等空位 |
| 等待中的喚醒 | 每段對話 5 個 | 拒絕 |
| 喚醒次數 | `web.self_wakes` | 拒絕，Agent 改為向你說明進度 |

## 限制

- 配額用滿時，那一次會失敗；不會在重置後補跑
- 不受信任的對話不能設定喚醒或排程；`uran agent` 的 session 與任務回合也不能使用 `schedule`
- 其他見[已知風險](../security.md#已知風險)

## 實作位置

- `core/src/schedules.rs` (資料與規則)、`core/src/commands/schedules.rs` (執行、tool、WebUI、CLI)、`core/src/commands/threads.rs` (喚醒)
- `moons/titania/proto/src/schedules.rs`：cron 與欄位的規則，core 與 titania 共用

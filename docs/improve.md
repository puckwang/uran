# 自我改善

不順的回合後，Agent 提出一則檢討；你核准後，它之後的 session 都會讀到。uran 另外記下發生過的狀況，讓 Agent 與你查重複的問題。

```mermaid
flowchart LR
  T["對話的回合"] -->|失敗、拒絕、用量異常| I["狀況"]
  I --> Q["usage_report、uran improve"]
  T -->|不順時請 Agent 檢討| L["對話中的核准卡片"]
  L -->|你核准| F["lessons.md"]
  F -->|session 開始、清除或壓縮之後| T
  F -->|你按「整理到 CLAUDE.md」並核准差異| C["Agent 的 CLAUDE.md"]
  C -->|session 開始| T
```

## 檢討

### 何時請 Agent 檢討

回合有下列任一種狀況，下一個 tool 完成時附上一段說明，請 Agent 做完任務後再想有沒有值得留下的作法：

- tool 失敗 3 次以上 (含 exit code 不是 0 的指令)
- 有動作被拒絕
- 用量診斷有異常 (cache 重寫不算；大的 tool 結果要 3 個以上)
- 回合用了 500 萬 token 以上 (含 cache read)

不會請的情況：

- [`agents.<名稱>.retro`](configuration.md#agents名稱) 為 `false`
- 對話處理過不受信任的任務
- 這個回合已請過，或這段對話已為同樣的狀況請過 (daemon 重啟後重新計算)
- Agent 等你核准的數量已達上限 ([`pending_approvals`、`pending_per_action`](configuration.md#agents名稱))
- 狀況發生後，回合沒有再用任何 tool

Agent 以 [`propose_lesson`](mcp-tools.md#提出檢討) 提出，不等你回答就結束回合。

### 核准

- 提出後是一般的核准 (`lesson`)：出現在那段對話與待辦，也可以用 [`uran approval`](cli/tasks.md#核准)
- 只有你能決定：不能設成自動核准，主對話也不能代核准
- 等你決定時對話照常使用，決定後也不會叫醒 Agent
- 拒絕過的不能以相同的文字再提出

### 核准之後

- 寫進 `~/.uran/agents/<名稱>/lessons.md`，agent 只能讀
- 新的 session 開始、清除或壓縮 context 之後，由 managed 的 `SessionStart` hook 載入，含在終端機開的。進行中的對話不會馬上讀到
- 說明檢討是工作習慣，不給任何權限；你的訊息與 `CLAUDE.md` 優先
- 在 Agent 頁的 CLAUDE.md 區塊檢視與移除。進行中的對話可能還記得移除的
- 刪除 Agent 時一併刪除；改名時跟著改
- 設定跟著這台的主機會[同步](hosts.md#記憶)這台核准過的檢討

### 長度

則數沒有上限，看總字數：

- 超過約 4,000 字元：核准卡片與 Agent 頁提醒你整理
- 最多 9,000 字元，超過時不能提出；已提出的核准不了，留在待辦，先移除幾則再核准。Claude Code 的 hook 輸出超過 10,000 字元時只給開頭一小段，所以先擋下
- 每則的內容與原因各 500 字元，單行純文字；遮蔽已登記的秘密、移除看不見的字元

## 整理到 CLAUDE.md

檢討變多時，在 Agent 頁的 CLAUDE.md 區塊按「整理到 CLAUDE.md」。uran 開一段新對話，請 Agent 把檢討合併進它自己的 `CLAUDE.md` (`/workspace/<名稱>/CLAUDE.md`)。

1. Agent 以 [`tidy_lessons`](mcp-tools.md#提出檢討) 讀 `CLAUDE.md` 與全部檢討，交出新的全文、整理了哪幾則與說明
2. 核准卡片 (`tidy lessons`) 列出差異與要移除的檢討；會刪掉或改寫原有的內容時，寫出幾行。看過全文才能核准
3. 你核准後，uran 寫入 `CLAUDE.md` 並移除整理過的檢討；新的對話才讀到

- 只有你能決定，同[檢討的核准](#核准)。拒絕時什麼都不變
- 等你核准時 `CLAUDE.md` 或那幾則檢討改過：不寫入，核准變成拒絕，請 Agent 重新整理
- 寫不進去時兩邊都不變，uran 會再試
- 寫入前的 `CLAUDE.md` 與檢討留在 `~/.uran/backups/memory/<名稱>/<時間>/`，和[同步記憶](hosts.md#寫入)共用最多 30 份，可以自己複製回去
- `CLAUDE.md` 含已登記的秘密、不是 UTF-8 或超過 64 KB 時不能整理
- [`retro`](configuration.md#agents名稱) 關閉時沒有按鈕，tool 也不能用；已核准的檢討照常載入
- **寫進 `CLAUDE.md` 後 Agent 自己就能改**，不像 `lessons.md` 唯讀。一定要保留的，留在檢討

## 重複的狀況

每個狀況有一個代號，只含種類，不含錯誤訊息、路徑或指令的內容。

| 代號 | 何時記下 |
|---|---|
| `tool:<tool>:<原因>` | tool 失敗，原因例如 `not_read` (還沒讀檔就修改)、`timeout`、`denied_by_rule`。不是 uran 提供的 MCP tool 一律記成 `mcp_other`，不認得的記成 `other` |
| `approval:<動作>:denied`、`…:expired` | 核准被你拒絕、過期 |
| `turn:failed:<原因>`、`turn:interrupted:daemon_restart` | 回合失敗、因 daemon 重啟而中斷。你按停止與配額用完不算 |
| `task:failed`、`dispatch:gave_up` | 任務失敗、批次分派一直無法開始 |
| `diag:<種類>` | 用量的診斷，同 [`usage_report`](mcp-tools.md#用量與自我調整) |

- **範圍**：WebUI 的對話、Thread 與任務回合。在終端機開的 session 不記
- **不算失敗**：指令的 exit code 不是 0 (例如測試沒過)、你中斷的動作
- **一個回合**：同一種狀況只算一次，最多記 20 種
- **保留**：30 天；每個 Agent 24 小時內最多 200 筆，超過的不記
- **查詢**：Agent 用 [`usage_report`](mcp-tools.md#用量與自我調整) 看自己最近 7 天的 (`troubles_7d`，最多 20 種)；你用 [`uran improve list`](cli/tasks.md#uran-improve) 看全部

## 匯出

`uran improve export` 印出一份 JSON，給你或別的 Agent 分析。uran 不會傳送。

- 含：狀況的代號與次數、檢討的數量、各 tool 的次數、各模型的 token
- 不含：Agent 的名稱 (改成 `agent-1`)、對話、路徑、錯誤訊息、自訂的 tool 與模型名稱
- 檢討的文字預設不含。以 `--lesson <編號>` 指定的才附上，而且要通過與 [`draft_issue`](mcp-tools.md) 相同的檢查：含秘密、主機路徑、內部網域或 Agent 名稱，或有秘密讀不到而無法比對時不附，並在 stderr 說明原因

## 稽核

事件 `improve`，先寫入，寫不進去就不執行。請求與決定另記在核准的稽核。

| `action` | 內容 |
|---|---|
| `lesson_add` | Agent、核准的編號、內容的 SHA-256，`loosening: true` |
| `lesson_remove` | Agent、檢討的編號 |
| `lessons_tidy` | Agent、核准的編號、移除的檢討的編號、新的 `CLAUDE.md` 的 SHA-256，`loosening: true` |

## 限制

- 歸類只看 Claude Code 錯誤訊息的固定字句。Claude Code 改了字句時，會歸成 `error`
- 檢討好不好由 Agent 與你判斷，uran 不衡量核准後有沒有改善；可以看同一種狀況的次數有沒有下降
- 其他見[已知風險](security.md#已知風險)

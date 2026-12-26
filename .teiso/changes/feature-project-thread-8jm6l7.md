# feature/project-thread-8jm6l7

## 已確定的決定

- 只在不順的回合後請 Agent 檢討，每個 Agent 可以關閉，預設開啟。
- 不另開頁面：以 tool 提出，在對話中以現有的核准卡片決定。
- 則數沒有上限。
- 核准的檢討寫進 uran 管理的唯讀 `lessons.md`，不改使用者的 `CLAUDE.md`。之後再做整理到 `CLAUDE.md`。
- 匯出預設不含檢討的文字；逐則指定，並通過 `draft_issue` 的檢查才附上。
- 只有使用者能核准，主對話不能代核准。

## 實作規格

- 核准動作 `lesson`，與 `setting` 相同由 uran 套用；不放進可以改成通知、代核准的清單。
- 狀況以固定規則歸類成代號，不經過模型，不留錯誤訊息的內容。
- 由 claude 的 stream-json 在記憶體累計，回合結束時寫進 `tasks.db`。
- 檢討的請求走回合中送訊息的 PostToolUse hook (`additionalContext`)；每個回合最多一次，每段對話對同樣的狀況只問一次。
- `lessons.md`、資料庫與核准的狀態在同一個交易中更新，寫不進去時都不變。
- `SessionStart` hook (`startup`、`clear`、`compact`) 載入 `lessons.md`。

## 自行決定的細項

- 不用 Stop hook 請 Agent 檢討：擋下結束會讓檢討取代最後的回覆。代價是狀況發生後沒有再用 tool 的回合不會問。
- 門檻：tool 失敗 3 次、任一次被拒絕、診斷異常，或 500 萬 token。後兩者是使用者說的「用量超過門檻」。
- 指令的 exit code 不是 0 算進「失敗 3 次」，但不記成狀況：測試沒過是平常的事。
- 其他 MCP server 的 tool 記成 `mcp_other`：名稱可能透露使用者的資訊。
- 核准只對新的、清除或壓縮後的 session 生效，不中途改變進行中的對話。
- `resume` 不載入：原本的 context 已經有。
- 總長最多 9,000 字元：Claude Code 的 hook 輸出上限是 10,000 字元。超過 4,000 時提醒整理。
- 等你核准的檢討不擋住對話，決定後也不叫醒 Agent：它不影響進行中的工作。
- 移除放在 Agent 頁的 CLAUDE.md 區塊：兩者都是 Agent 每個 session 會讀的文字。

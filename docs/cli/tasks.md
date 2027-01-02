# Task List 與核准的命令

`uran task`、`uran chat`、agent 之間的協作與核准。共通行為與命令一覽見 [CLI](README.md)。

## `uran task`

```
uran task add "review MR !3" < note.md     # 內文從 stdin (上限 64 KB)
uran task list                             # 未結束的任務 (含最後更新時間)；--all 含已結束
uran task add "改 README" --agent docs < note.md   # 指定給 Agent
uran task add --mr team/app!12 --agent amend < review.md   # 把 MR 指定給 Agent (例如依 review 修改)
uran task add --issue team/app#7 < /dev/null                # 由 Issue 建立任務，不指定 Agent
uran task questions                        # agent 的提問 (ask_human)；--all 含已回答
uran task answer 4 "用 PostgreSQL"          # 回答提問 4 (提問的編號，不是任務的)：任務重新排隊給提問的 agent
uran task show 3                           # 內文、結果與最近 100 筆事件
uran task cancel 3
uran task requeue 3 [--agent dev]          # 失敗或取消的任務送回佇列，可同時指定 Agent
```

- **狀態**：`queued` → `claimed` → `done`／`failed`
    - 使用者可取消 `queued`、`claimed`，可把 `failed`、`cancelled` 送回 `queued`
- **claim**：一個任務只會被一個 agent claim
    - 只有 claim 的 agent 能完成它
    - agent 名稱沒有認證，見[已知風險](../security.md#已知風險)
- **直接 claim 或核准**：任務指定給這個 agent 時直接 claim
    - 未指派的只有開了[任務佇列](../tasks.md#任務佇列)的 agent 能 claim，再依 `claim` 權限 ([GitLab 設定](../gitlab/configuration.md))：允許直接 claim (不受信任的任務除外)，詢問時第一次回傳 `pending_approval`，核准動作 `claim`，綁定任務與 agent，拒絕時錯誤
    - 指定給別的 agent 的任務不能 claim，`list_tasks` 也不列出
    - 設定讀不到時未指派的任務一律不能 claim
- `--agent`：指定給 Agent，要已設定且開了[任務佇列](../tasks.md#任務佇列) (`uran agent <名稱> --modes coordinate,tasks`；`--modes` 取代整個清單，要列出想保留的模式)
    - 只有它能 claim
- `--mr <專案>!<iid>`、`--issue <專案>#<iid>`：由既有的 MR 或 Issue 建立任務
    - 觸發關閉時用這個補建
    - `--agent` 省略時不指定
    - 專案為 id 或 `group/project`
    - 內文為 stdin 或 `--body-file`，例如 review 的結論
    - core daemon 確認範圍、開啟中與建立者信任後才放行
    - 建立者信任依 `allow_untrusted_creators`
    - Issue 另要 `gitlab.allow.process_issue`，機密 Issue 拒絕
    - 不符時關閉並寫明原因；GitLab 暫時讀不到 (斷線、逾時、限流、5xx) 時每 30 秒重試，約 30 分鐘後才關閉，並在 WebUI 通知
    - 同一個 MR 已有進行中的任務時拒絕
- `questions`、`answer`：agent 以 `ask_human` 提問時，任務回到 `queued`，等回答後只交給它
    - `answer` 的編號是 `questions` 列出的 `question N`，不是任務的編號
    - 回答 ≤ 4000 字元，只能回答一次
    - 取消或結束的任務不能回答
    - WebUI 任務頁也可回答
- `requeue`：`failed`、`cancelled` 的任務回到 `queued`，同一個任務
    - 清除 claim、指定的 Agent 與結果，舊的結果寫進事件 (`uran task show` 看得到)；清掉指定時印出原本是誰
    - `--agent <名稱>`：同時指定給它，條件同 `add --agent`；已在佇列的任務要改指定時先 `cancel` 再 `requeue --agent`
    - Thread 的任務拒絕：在 WebUI 的任務頁重新開啟，或取消封存那段 Thread
    - `--mr`、`--issue` 任務還沒確認時保留指定的 Agent，重新確認範圍與信任
    - 同一個 MR／Issue 已有其他進行中的任務時拒絕
    - `repo` 任務拒絕
- **輸出**：`uran task list` 把控制字元、bidi、換行換成 `?`；`show` 的內文與結果保留換行
    - 建立者不受信任的 GitLab 任務在 source 欄加 `!`
    - status 欄 `question`：等待回答
    - `approval`：等待核准或 core daemon 確認
- **daemon**：`uran task` 不需要 core daemon 執行

agent 以 [MCP tool](../mcp-tools.md#任務) 處理任務，例如對 agent 說「每隔幾分鐘查一次 Task List，有任務就 claim 並處理」。

## `uran chat`

WebUI 的[對話](../web/chats.md)。開始、送出與回答權限詢問只在 WebUI。

- `list`：未封存的對話：id、Agent、任務、來源、狀態、主對話 (Thread 的 `PARENT`，id 的前 8 字)、最後活動
    - `--all` 含已封存 (`closed`)
    - 最多 1,000 段，超過時在 stderr 說明只列出最近有活動的
- `show <id>`：對話的事件，控制字元、bidi、零寬字元換成 `?`；主對話給 Thread 的一句標 `(from <Agent>)`
- `stop <id>`：停止執行中的回合，稽核 `chat` `stop`
    - 由 core daemon 停止，15 秒內沒有停止時錯誤 (例如服務未執行)
    - 沒有執行中的回合時錯誤

## `uran schedule`

[排程](../web/schedules.md)：定期排程、對話中等待的喚醒與盯的 MR。不需要 core daemon 執行，但到時間要有 daemon 才會開始。

```console
$ uran schedule add reviewer "晨間 MR 檢查" "0 9 * * 1-5" "看有沒有新的 MR 要審，寫成三行摘要"
added schedule 3; next: 2026-12-23 09:00
```

- `list`：id、種類、狀態、Agent、cron、下一次、上一次的結果、名稱；盯 MR 的對象與原因列在下一行
- `add <agent> <名稱> <cron> <內容>`：規則同[前端 API](../web/schedules.md#前端-api)；新增後立即啟用
    - `--same-chat`：接續上一次的對話
    - `--no-catch-up`：錯過時不補跑
- `pause`、`resume`、`run`、`remove <id>`：暫停、啟用、立即執行、刪除；喚醒只能 `run`、`remove`，盯 MR 不能 `run`
    - 修改在 WebUI

## `uran confirmations`

Agent 先做、等你追認的[追認](../web/confirmations.md)。與 `uran confirm` (套用 WebUI 提出的設定) 無關。

```console
$ uran confirmations list
#31 [open] 閒置多久要重新登入？ (main, 12-22 19:40)
    chose:  30 分鐘，和舊系統相同
    undo:   改 auth/session.ts 與 2 個測試
    why:    需求沒寫，舊系統是 30 分鐘
    other:  15 分鐘 (填長表單時容易被登出)
    refs:   auth/session.ts:12
    chat:   0f8fad5b-d9cb-469f-a165-70867728950e 修登入逾時
```

- `list`：未回答、之後再說、送出中的；`--all` 含已處理的
- `agree <id>…`、`later <id>…`：同意、之後再說；有一筆不能做就整批拒絕
- `change <id> <內容>`：改成別的作法，由 core daemon 送回原對話並開始新回合
    - `--reopen`：對話已封存或 Thread 的任務已取消時，同意取消封存並重新開啟任務
    - `--agent <名稱>`：對話已刪除或不能取消封存時，帶進這個 Agent 的新對話
- 取消送出、移回、找回在 WebUI

## `uran improve`

[自我改善](../improve.md)：發生過的狀況與你核准的檢討。

```console
$ uran improve list
   12  tool:Edit:not_read (main, reviewer)
lesson #3 main: 修改前先重讀檔案，一次改完同一個檔案
```

- `list [--days <1-30>]`：最近幾天的狀況 (預設 7 天)，次數多的在前；以及全部的檢討
- `export [--days <1-30>] [--lesson <編號>]…`：印出可以分享的 JSON (預設 30 天)，內容見[匯出](../improve.md#匯出)；不會傳送
    - `--lesson`：附上這則檢討的文字，可重複

## 流程

`uran flow` 執行與查看[流程](../web/flows.md)。`run` 要先[開啟](../configuration.md#功能)流程。新增、修改、還原與回答「等你確認」在 WebUI。

```sh
uran flow run 標準開發 "登入逾時改成 30 分鐘"
```

- `list`：所有流程、還沒結束的執行與最近 10 次結束的
- `show <流程>`：每一步由誰做、要做的事與下一步
- `run <流程> <任務>`：開始一次執行，由 core daemon 接手；daemon 沒在執行時，啟動後才開始
- `stop <執行的 id>`：停止一次執行，可以在 WebUI 繼續
- `<流程>` 是 id 或名稱；同名時要用 id

## agent 之間的協作

agent 以 MCP 協調，沒有對應的 CLI，見 [MCP tool](../mcp-tools.md#協作)。

## 核准

`uran approval` 核准 agent 的高風險操作。核准 `package`、`learn`、`component`、`transfer`、`forward`、`setting`、`flow`、`edit flow`、`lesson`、`tidy lessons` 時直接套用，其他由 agent 帶 `approval_id` 重試時使用。

| 動作 | 來源 |
|---|---|
| `push ci` | `push`：改 CI 設定、空專案的第一次 push |
| | `push`：超過一般上限、force push、別人 MR 的來源分支 |
| `review approve`、`review unapprove` | `review` |
| `related mrs` | `request_related_mrs` |
| `review large MR`、`continue agent chain` | oberon 的任務：大 MR、任務鏈超過 3 層 |
| | 拒絕時標 `agent::declined` |
| `claim` | `claim_task`：不是指定給自己，`claim` 權限為詢問或任務不受信任 |
| `transfer` | `transfer_task`：對方沒有執行中的 session 且不能直接接手 |
| `read mr` | `read_mr`：範圍外的 MR |
| `package` | `request_package` |
| `learn` | `request_learn_mode`：開始[套件學習模式](policy.md#學習模式)；一律由你決定，核准時起算 |
| `component` | `request_component`：由 core daemon 在背景安裝，失敗時改為 `denied` |
| `forward` | `request_forward` |
| `setting` | `propose_setting`：改一項設定，或在 Environment 允許一個網域；一律由你決定 |
| `lesson` | `propose_lesson`：一則[檢討](../improve.md#檢討)；一律由你決定，移除在 WebUI 的 Agent 頁 |
| `tidy lessons` | `tidy_lessons`：把檢討[整理到 `CLAUDE.md`](../improve.md#整理到-claudemd)；一律由你決定，`uran approval show` 看得到差異 |
| `flow` | `start_flow`：執行一個流程；一律由你決定，核准後由 uran 開始 |
| `edit flow` | `edit_flow`：[放寬流程](../web/flows.md#要你核准的修改)；一律由你決定，核准後由 uran 套用 |
| `ask` | `request_approval`：核准只代表同意，不執行任何操作 |
| `comment` | `comment_on`，`gitlab.comment_any = ask` 時 |
| `label` | `label_on`，`gitlab.label_any = ask` 時 |
| | 綁定 agent、專案、iid 與清洗後的內容 |
| | 摘要是整則留言 (保留換行，`uran approval list` 仍是一筆一行)；放不下時寫明只顯示多少，全文用 `uran approval show <id>` |
| `gitlab <操作>` | 權限為「詢問」的 GitLab 操作 (`push`、`comment`、`create_mr`、`issue_update`、`mr_update`、`pipeline`、`merge` 等)，綁定 agent、任務與參數；agent 帶 `approval_id` 重試 |
| `auto untrusted` | 舊版 Auto 留下的不受信任任務核准 (已核准的仍可用來開始) |
| `reply` | `propose_reply`：核准後 daemon 以 bot 身分發出，agent 不重試 |
| | CLI 核准發出原文；要先預覽、編輯請用 WebUI 的待辦 |
| | 摘要只有第一行，整則在 WebUI 看 |

- **流程**：agent 呼叫 → 等你執行 `uran approval approve <id>` (或 WebUI) → miranda 自動帶 `approval_id` 重試，agent 拿到結果
    - 10 分鐘還沒決定時 agent 得到 `pending_approval: <id>`，之後由 agent 再等或重試，見 [MCP tool](../mcp-tools.md)
    - 不必通知 agent 已核准
- **綁定**：核准綁定請求內容，push 綁定當時的 commit
    - 內容不同、別的 agent 都不適用
    - 等待中的請求 24 小時未處理即過期；核准後 24 小時內有效，從核准時起算
    - 任務取消、Agent 刪除或改名時，它的核准失效；任務完成或失敗時，還要持有任務才能執行的 (GitLab 操作、轉移等) 失效
    - 只能用一次；確定沒有送到或沒有改動 GitLab 時 (oberon 未連線、限流等) 不算用掉，可以再用同一個
    - `ask` 例外：只供 `approval_status` 查詢，核准後不過期
    - `auto untrusted` 例外：核准後不過期 (排隊等並行名額時不必再核准)；任務內容或 MR 的 HEAD 改變時要重新核准
    - 相關 MR 的核准在每個 MR 都成功後才用掉
- **直接套用**：`package`、`forward`、`transfer`、`setting`、`edit flow` 核准後由 uran 套用
    - 暫時失敗 (等鎖逾時、讀不到設定、稽核或存檔失敗) 時保持核准：daemon 每 30 秒重試 (有 Environment 被誘餌檔鎖住時不重試)，或再 `approve` 一次
    - 永久轉送已滿或 port 有衝突時維持等待中並說明原因 (核准之後才發生時放回等待中，任務事件記 `approval_reopened`)，處理後再核准或拒絕
    - 不能套用 (Environment 已刪除、任務已不是 agent 的、設定在等待期間改過) 時改為拒絕，任務事件記 `approval_failed`
- `list`：附到期時間
    - CI push 的摘要先列 CI 設定本身

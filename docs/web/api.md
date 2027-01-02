# WebUI 的 API

瀏覽器呼叫的前端 API，與 core、titania 之間的控制通道。行為與權限見 [WebUI](README.md)。

## 前端 API

同源、JSON。回應的結構見 [titania 協定](../../moons/titania/docs/protocol.md#前端-api-的回應)。

加入的[主機](../hosts.md)：`GET /api/hosts` 列出 (狀態、連上或斷線的時間 `since_ms`、下次重試 `retry_ms`、延遲 `latency_ms`、設定最近一次確認跟上 `synced_ms`、等它連上才送的 Agent 訊息數 `unsent`)，`GET /api/hosts/servers` 列出分享中的 server，`POST /api/hosts/servers/stop` (`{id}`) 停止；`POST /api/hosts/egress` (`{host, value, allow}`) 放行或收回只給那一台的網域、`host:port`，回 `{applied}`，那台的[對外網路](../hosts.md#對外網路)要已由這台提供；其他 API 改用 `/api/h/<主機>/…` 就在那台執行。登入、session、即時更新與主機清單除外；檢查 (session、CSRF、大小) 與本機相同。

| Method 與路徑 | 用途 |
|---|---|
| `POST /api/login` | 登入，回 token |
| `POST /api/logout` | 登出 |
| `GET /api/session` | 確認 session，只回帳號 |
| `GET /api/overview` | 總覽，快取 5 秒 |
| `GET /api/dashboard?range=` | 總覽的 widget 資料，`range` 只接受 `1h`、`24h`、`7d`，位元組完全相等 |
| | 主機稽核讀不到時 `audit_error` 為 true，`security`、`gitlab` 為空 |
| `GET /api/quota` | 訂閱配額：5 小時、每週的已用百分比與重置時間，百分比為 0–100 的整數 |
| `GET /api/usage?range=&agent=&tool=` | [用量分析](screens.md#用量分析)：`range` 只接受 `1h`、`5h`、`24h`、`7d`、`30d`；`agent` 必填，空字串為全部，有值時全部數字只算它 (`agents` 仍列出期間內有用量的)；`tool` 必填，空字串為全部，有值時只算期間內用過它的 session (關係圖除外；`tool_names` 仍列出期間內用過的，最多 200)；趨勢、session (最多 200，`session_count` 為全部的數量)、模型、tool (最多 50)、各 Agent 的 skill (最多 200)、關係圖 (`talks`：誰找誰，最多 500 筆，節點為 `you`、`agent:<名稱>`、`thread:<id>`)；趨勢、模型、tool 與 skill 含沒列出的 session |
| `GET /api/usage/session?agent=&session=` | 一個 session 的每次 API 呼叫 (最多 5000 點，超過時取樣)、大的 tool 結果、壓縮與 subagent；`session` 為小寫 hex 與 `-` (8..=64)；只讀這個 Agent 有用量紀錄的 session，其他回 `found: false` |
| `POST /api/decoy/ack` | 解除 Environment 誘餌檔的鎖：`{name}`，放寬 |
| | 沒有鎖時拒絕 |
| `GET /api/agents` | Agent：狀態，與[工作模式](modes.md)的 `modes`、`coordinates`、`thread_depth`、`effort` (設定外的名稱為空、`1`、`null`)；開著遠端控制時有 `remote` (狀態、原因、網址、最近的對話) |
| | 工作模式總覽 (Agent × 模式) 與「有沒有 Agent 開任務佇列」(`configured` 且 `modes` 含 `tasks`) 都由這份清單算 |
| `GET /api/agents/remote-chat?name=&id=` | 一段[遠端控制的對話](chats.md#遠端控制的對話) 的最後內容：`{title, last_ms, events, truncated}`，`events` 同對話的事件。`id` 為小寫的 UUID，要在 `remote.chats` 列得出來，否則 409 |
| `GET /api/agents/detail?name=` | Agent 的設定 (含 `modes`、`coordinates`、`thread_depth`、`effort`、`approves`、`conduct`、`handoff_to`、`mcp`；`approves`、`conduct` 沒設時為預設)、核准過的[檢討](../improve.md#檢討) (`lessons`)、用量 |
| `POST /api/agents/save` | 儲存設定：Environment、模型、permission mode、工作模式 (`modes`)、可指揮的其他 Agent (`coordinates`)、可用的 MCP Server (`mcp`，省略時保留原本的)、可以交接檔案的 Agent (`handoff_to`，規則同 `coordinates`，省略時保留原值)、Thread 層數 (`thread_depth`)、`effort`、代你核准的請求 (`approves`)、指揮的細項 (`conduct`)、頭像的圖示 (`icon`)、顏色 (`color`；省略時保留原值，`null` 為由名稱決定) 與樣式 (`icon_only`；省略時保留原值)、同時執行的任務 (`parallel`)、`compact`、`compact_tokens`、`context_1m`、`subagent_model`、`read_gate`、等待中的核准上限 (`pending_approvals`、`pending_per_action`；省略時保留原值，`null` 為預設，調高時稽核記 `loosening`)、配額用完後 (`quota_resume`：`auto`、`notify`、`off`；省略時保留原值，`null` 為 `auto`)、遠端控制 (`remote`：布林，省略時保留原值，開啟時稽核記 `loosening`) |
| | `modes`：`coordinate`、`tasks` (對話不列)；`coordinates`：Agent 名稱 (不含自己) 或 `["*"]`；`thread_depth`：1..=3；`effort`：`low`、`medium`、`high`、`xhigh`、`max`；`approves`：[可代核准的名稱](../configuration.md#agents名稱)，位元組完全相等、不重複，空為關閉；`conduct`：[9 個欄位](../configuration.md#agents名稱)的物件，省略的欄位為預設，不認得的欄位、超出範圍、`max_active` 大於 `max_tree` 時拒絕 |
| | `modes`、`thread_depth`、`effort`、`approves`、`conduct` 省略時保留原值 (新建時為空、`1`、預設、預設、預設；`modes`、`thread_depth`、`approves`、`conduct` 不接受 `null`，`effort` 的 `null` 為預設)；`icon`、`parallel` 省略時為無、`1`；其餘省略或 `null` 為預設，範圍見 [`agents.<名稱>`](../configuration.md#agents名稱) |
| | 開模式、多了可指揮的 Agent (含改成 `*`)、層數變大、多了代你核准的請求、`conduct` 放寬為放寬 (稽核記 `loosening`) |
| `POST /api/agents/file` | 寫入 `CLAUDE.md` 或 Tool 權限：`{name, file: memory\|settings, text, base}`，`base` 為開頁時 `memory_sha256` 或 `settings_sha256`；檔案之後被改過時 409。回傳 `{text, sha256}`：存好的內容在頁面上的樣子 (遮蔽秘密與隱藏字元) 與它的 SHA-256，作為接著儲存的 `base` |
| `POST /api/agents/lesson-remove` | 移除一則檢討：`{name, id}` |
| `GET /api/agents/memories?name=&q=` | Agent 的[記憶](screens.md#agent-頁)：`{files: [{file, about, bytes, lines, modified_ms, sha256, readable, hits: [{line, text}]}], more}`。`q` 最多 100 字，比對檔名與遮蔽後的內容，空的列出全部；`hits` 最多 2 行；最多 500 個檔案，還有時 `more` 為 `true` |
| `GET /api/agents/memory?name=&file=` | 一個記憶檔 `{text, sha256}`；`file` 只能是檔名 |
| `POST /api/agents/memory/save` | 修改已有的記憶檔：`{name, file, text, base}`，`base` 為讀到時的 `sha256`，之後被改過或 Agent 有回合在執行時 409。回傳 `{text, sha256}` |
| `POST /api/agents/memory/delete` | 刪除記憶檔：`{name, file, base}`，409 同上 |
| `POST /api/agents/memory/backup` | 請 Agent 整理記憶之前先備份全部的記憶檔：`{name}`。有一個留不下來時 409 |
| `POST /api/agents/delete` | 刪除 Agent：`{name}` |
| | 有 session、持有或被指定任務時拒絕 |
| `POST /api/agents/rename` | Agent 改名：`{name, to}`，條件同 `uran agent --rename` |
| `GET /api/environments` | Environment，含 `settings`、`claude_edit`、`ssh` (每把 key 的名稱、目的地、公鑰、主機指紋；私鑰讀不到時 `fingerprint`、`authorized_key` 為 `null`)、`secrets` (名稱、說明、值是否讀得到，不含值)、`mcp` (名稱、網址、登入用的 secret 名稱、可用的 Agent)、`components`、`components_job` |
| `POST /api/environments/save`、`/api/environments/delete` | 儲存、刪除 |
| | 儲存時 `memory` (Environment 的 CLAUDE.md) 可省略，省略時不變 |
| | 新增時帶 `create: true`：同名的已存在時回錯誤 `name: already exists`，什麼都不改；省略或 `false` 時覆寫 |
| `POST /api/environments/rename` | Environment 改名：`{name, to}`，條件同 `uran env rename`，暫時轉送與[對話](chats.md)跟著改 |
| `POST /api/environments/components/save` | 變更[環境元件](validation.md)，在背景安裝；進行中與失敗的原因在 `GET /api/environments` 的 `components_job` |
| `POST /api/environments/components/versions` | 官方 image 有的版本：`{kind}`，由新到舊，core 快取 1 小時 |
| `POST /api/environments/components/check` | 有更新的元件：`{name}` |
| `POST /api/environments/claude/save` | Environment 的 CLAUDE.md、settings.json |
| `POST /api/environments/claude/edit` | 讓 Agent 修改：`{name, minutes}`，放寬 |
| `POST /api/environments/claude/edit/stop` | 結束 |
| `POST /api/environments/claude/review` | 檢視後套用或捨棄：`{name, apply}` |
| `POST /api/environments/secrets/set` | 給 agent 的 secret：`{environment, name, about, value, create}`，新增時為放寬 |
| | `value` 為 `null` 時只改說明；`create: true` 時同名的已存在就拒絕，`false` 時不存在就拒絕 |
| `POST /api/environments/secrets/unset` | 移除：`{environment, name}` |
| `POST /api/environments/secrets/pause`、`…/secret-files/pause` | 一次暫停或恢復：`{environment, names, paused}`，1 到 32 個 (機密檔案 16 個)；有一個不行就都不改，恢復為放寬 |
| `POST /api/environments/secret-files/set` | 給 agent 的機密檔案：`{environment, name, about, data, mask, plain, create}`，新增或改遮蔽的選擇時為放寬 |
| | `data` 為 base64，`null` 時內容不變；`create` 同上 |
| `POST /api/environments/secret-files/unset` | 移除：`{environment, name}` |
| `POST /api/environments/secret-files/inspect` | 看檔案有哪些 key、會遮蔽哪些：`{environment, name, data}`；不儲存，不回值 |
| | `name` 為既有的檔案 (依存著的選擇判斷)，`null` 為新增；`data` 為 `null` 時看既有檔案目前的內容 |
| `POST /api/environments/mcp/add` | 新增 [MCP Server](../mcp-servers.md)：`{environment, name, url, secret}`，放寬；同名的已存在就拒絕 |
| `POST /api/environments/mcp/remove` | 移除，並取消所有 Agent 的勾選：`{environment, name}` |
| `POST /api/environments/ssh/scan` | 抓取 SSH 主機的指紋：`{host}`，回 `{host_key, fingerprint, gitlab}`；`gitlab` 為設定的 GitLab 主機 |
| `POST /api/environments/ssh/add` | 產生 key 並加入：`{name, environment, user, host, host_key}`，`host_key` 是核對過的那一把，放寬 |
| | 回 `{key: {name, destinations, fingerprint, authorized_key, host_fingerprints}, start}`；`start` 為 `true` 時簽章容器沒有在執行 (例如 Environment 的第一把 key)，要執行 `uran start` |
| `POST /api/environments/ssh/edit` | 修改：`{name, new_name, login, new_key}`，回 `{key, start, problems}`。改 `login` 或 `new_key` 是放寬 |
| | `login`：`null` 為不變，或 `{user, host, host_key}`；`host` 不變時 `host_key` 可為 `null` |
| | `new_key`：`null` 為不換、`"generate"` 由 core 產生、`{"paste": 私鑰檔的內容}` |
| | `problems`：已存檔但沒有完全套用的部分。`egress` 沒有重建、`load` 簽章容器還沒載入 key、`old_file` 舊名稱的私鑰檔刪不掉 |
| `POST /api/environments/ssh/remove` | 移除：`{name}`，先收回 key 再切斷連線 |
| `POST /api/environments/ssh/pause` | 一次暫停或恢復：`{names, paused}`，1 到 32 個；有一個不行就都不改，恢復為放寬。回 `{start}`，意義同 `add` |
| `POST /api/system/apply` | 重建設定已變更的 Environment 容器，即 `GET /api/system` 的 `outdated` |
| | 有 session 的等結束後由 daemon 重建，失敗時每 30 秒重試 |
| | 回 `{applied, waiting, failed}`；一個重建失敗時繼續其他的，`failed` 為 `{environment, reason}` |
| `GET /api/system/restart/status` | [套用設定](README.md#套用設定)的狀態：`{needed, updated, restart, phase, turns, services, web, last, follows?}` |
| | `needed` 為有設定或新版還沒套用；`updated` 為 uran 已換成新版，執行中的還是舊版；`restart` 為要重啟 daemon 才能套用；`phase` 為 `idle`、`waiting`、`running`；`turns` 為執行中的回合數；`services` 為會重建共用的服務 (對外連線中斷)；`web` 為 WebUI 的開關、網址、帳號或密碼有變更，要重新登入；`last` 為 `{at_ms, auto, error}` 或 `null` |
| `POST /api/system/restart` | 套用設定：`{action}`，`wait` (等回合結束)、`now` (立即)、`cancel` (取消等待)；不必重啟的，`wait` 也立即開始 |
| `POST /api/system/update-claude` | [更新 Claude Code](README.md#更新-claude-code)：`{}`，開始後就回應，進度見 `GET /api/settings/version` |
| `GET /api/tasks?status=open\|all&q=&agent=` | 任務：符合的最新 200 筆，新的在前；`q` 篩選標題，`agent` 只列它處理的與指派給它的 (都必填，可為空) |
| | [Thread 的任務](threads.md#任務) 另帶 `chat_id` (執行的 Thread)、`chat_title` (開它的對話的標題，已遮蔽)、`parent` (父任務)；`source` 為 `thread` (自訂) 或 `mr`、`issue` |
| | `queued` 的任務另帶 `assignee` (指定的 Agent，只有它能開始)；保留中的帶 `waiting`：`checking` (向 GitLab 確認項目)、`answer` (等你回答)、`approval` (等核准) |
| `POST /api/tasks` | 新增 |
| `POST /api/tasks/{id}/cancel` | 取消 |
| `POST /api/tasks/{id}/requeue` | 送回佇列，清掉指定的 Agent |
| `POST /api/tasks/{id}/reopen` | [重新開啟](../tasks.md#重新開啟) `done`、`failed`、`cancelled` 的任務：Thread 的任務取消封存那段 Thread、回到 `claimed`；其他回到佇列。放寬 (稽核記 `loosening`) |
| `POST /api/tasks/mr` | 由既有的 MR 或 Issue 建立任務：`{kind, project, iid, agent, body, start}`；`start` (選填) 時排入分派佇列，需要 `agent` |
| | `kind` 省略為 `mr`，`agent` 省略時不指定 |
| `POST /api/tasks/dispatch` | [批次分派](gitlab.md#批次分派)：`{agent, items: [{kind, project, iid}], body, start}`，`items` 1 到 50 個、不重複；結果逐項列出 |
| | `start` 為 `true` 時放寬 (排入分派佇列) |
| `POST /api/tasks/transfer` | 轉移：`{id, to}`；`to` 沒開任務佇列、任務是 Thread 的任務時拒絕 |
| `POST /api/tasks/answer` | 回答 agent 的 `ask_human` 提問：`{question_id, text}`，任務重新排隊給提問的 agent |
| `GET /api/approvals?status=pending\|all`、`POST /api/approvals/{id}/approve\|deny` | 核准；`with_parent: true` 為[主對話決定中](threads.md#先不打斷你)，總覽的待核准數不計 |
| | 回覆 (`reply`) 的核准可帶 `{text, confirm}`：編輯後的內容，body 上限 192 KiB；`confirm` 選用，見[內容像金鑰](gitlab.md#內容像金鑰)；其他核准與拒絕的 body 只能是 `{}` |
| `GET /api/approvals/{id}/reply` | Agent 提出的回覆：`{id, task_id, agent, kind, project, iid, body, sha256, status, edited}` |
| | `body` 是 markdown 原文，遮蔽秘密；不是回覆的核准回錯誤 |
| `GET /api/approvals/{id}/text` | 核准的完整摘要與要送出的全文：`{id, status, summary, text}`，遮蔽秘密；沒有全文時 `text` 為 `null` |
| `GET /api/tasks/{id}/drafts` | MR 任務上 bot 的 draft note：`{total, drafts: [{id, note, truncated, path, line, reply, task_id, task_ended}]}`，最多 20 則 |
| | `task_id`：建立這則 draft 的任務 (core 的任務事件)，不知道時 `null`；`task_ended`：那個任務已取消或失敗 |
| `POST /api/tasks/{id}/drafts/publish` | 送出 bot 在這個 MR 上、清單上看過的 draft note：body `{draft_ids}` (1 到 20 個，不重複)，結果 `{published, total, failed?}`：中途失敗時 `failed` 為原因，`published` 為已送出的數量 |
| `POST /api/tasks/{id}/drafts/delete` | 刪除一則：`{draft_id}` |
| | 不是 MR 任務、draft note 不屬於這個 MR 都回錯誤 |
| `GET /api/audit?source=&days=&q=&page=&size=` | 稽核 |
| `GET`、`POST /api/settings/network`、`POST …/network/remove` | 網路白名單；清單每筆 `{domain, include_subdomains, paused}` |
| | 移除的回覆帶 `covered_by` (字串，沒有則省略)：仍允許它的萬用項目、SSH 金鑰 (`ssh.<名稱>`) 或 MCP Server (`mcp.<Environment>.<名稱>`)，agent 還連得到；加入暫停中的網域回錯誤，說明要恢復 |
| `POST /api/settings/network/pause` | 一次暫停或恢復：`{domains, paused}`，1 到 500 個、不重複，為清單上的原樣 (規則同移除)；有一個不行就都不改，只套用一次 |
| | 回 `{still: [{domain, covered_by}]}`：暫停後仍連得到的，`covered_by` 同上 |
| `GET`、`POST /api/settings/packages`、`POST …/packages/remove` | 套件白名單；清單每筆 `{ecosystem, name, paused}` |
| `POST /api/settings/packages/pause` | 一次暫停或恢復：`{packages: [{ecosystem, name}], paused}`，規則同移除 |
| | 移除一次可多個：`{packages: [{ecosystem, name}]}`，1 到 500 個、不重複；有一個不在白名單就整批不移除，只重建 portia 一次 |
| `POST /api/packages/info` | 審查套件時的資料：`{ecosystem, name}` → 授權、下載數、star、原始碼、漏洞 ([套件檢查](../packages.md)) |
| `GET`、`POST /api/settings/config`、`POST …/config/cancel` | 設定：目前值、儲存、取消提案 |
| `POST /api/settings/config/check` | 儲存前檢查：這些變更是否使 GitLab 任務停止處理 (不寫入) |
| `GET /api/notices` | 給管理者的通知 (例如 push 被秘密掃描擋下)，新的在前 |
| | 主對話的核准帶 `due_ms`：生效的時間 (epoch ms)，不會自動生效時為 `null` |
| | Agent 發的 (`kind` 為 `agent`) 帶 `chat`、`chat_title` (終端機的 session 沒有) 與 `untrusted` (處理過不受信任的內容) |
| `GET /api/terms` | 條款風險：驗證方式、可觸發的人數與名單、警告 |
| `GET`、`POST /api/settings/secrets` | Secret：是否已設定與更新時間、寫入 |
| `POST /api/settings/secrets/copy` | 把這台已存的 Secret 送到跟著這台設定的主機：`{name, host}`，不收也不回傳值 |
| `GET /api/settings/access` | 主機連線、自備憑證的到期日、資料目錄，供畫面組出[終端機的指令](components.md#顯示與操作)；不含私鑰與密碼 |
| `GET /api/settings/version` | 版本，以及 Claude Code 是否正在更新、上次更新失敗的原因 |
| `POST /api/csp-report` | CSP 違規寫進 `daemon.log` 與主機稽核 |
| | titania 每分鐘最多轉給 core 10 筆，超過回 429 |
| `GET /api/system` | 系統：每個容器的資源用量、主機上資料目錄所在磁碟的用量 |
| `GET /api/agents/usage` | 每個 agent 的 CPU、RAM、Swap、Background 與程序，含所有 Environment 容器 |
| `GET /api/tasks/{id}/events` | 任務本身、事件、來源類型，與 MR／Issue、專案的 GitLab 連結 |
| `/api/chats…` | 對話，見[對話的 API](chats.md#前端-api) |
| `/api/flows…` | 流程，見[流程的 API](flows.md#前端-api) |
| `/api/lobby…` | 大廳，見[大廳的 API](lobby.md#前端-api) |
| `/api/schedules…` | 排程，見[排程的 API](schedules.md#前端-api) |
| `/api/confirmations…` | 追認，見[追認的 API](confirmations.md#前端-api) |
| `GET /api/restored`、`POST /api/restored/decide` | [還原後暫停的事](../backup.md#還原之後)；決定為 `{id, resume}` |
| `GET /api/memories`、`POST /api/memories/decide` | [其他主機改過的記憶](../hosts.md#記憶)；決定為 `{from, agent, digest, accept, theirs?}`，`digest` 和現在的不同時拒絕。加入的主機不能用 |
| `GET /api/db/pair`、`POST /api/db/pair/act` | [資料庫的一主一備](../hosts.md#資料庫)；操作為 `{action, host}`，`action` 為 `standby`、`stop`、`promote`、`keep_here`、`keep_there`、`switch_here`、`switch_there`。`host` 是畫面上的另一台，和現在的不同時拒絕。加入的主機不能用 |
| `/api/reviews…` | 送出前的審核，見[審核的 API](reviews.md#前端-api) |
| `/api/gitlab/…` | GitLab 頁與總覽的 GitLab widget，見 [GitLab 頁的 API](gitlab.md#前端-api) |
| `GET`、`POST /api/settings/upstreams` | 私有 registry：清單、新增 `{ecosystem, name, url, auth, credential?, ca?, allow_http?, public_redirect?}` |
| `POST /api/settings/upstreams/remove`、`…/order` | 移除 `{ecosystem, name}`、順序 `{ecosystem, names}` |
| `GET`、`POST /api/settings/permissions` | 內建規則與要核准的動作：清單為 `{name, kind, mode, default}`；修改為 `{names, mode}`，`mode` 為 `deny`、`ask`、`notify`、`silent` 或 `null` (恢復預設)。放寬時稽核記 `loosening` |
| `GET /api/settings/tool-scan` | 內容掃描的規則：`{name, pattern, regex, action, agents, except, tools, results, paused}` |
| `POST /api/settings/tool-scan/save` | 新增或修改 `{old, rule}`：`old` 是原本的名稱，新增時為 `null`；`rule` 的欄位同上，都必填 |
| `POST /api/settings/tool-scan/remove`、`…/try` | 移除 `{name}`；試一段文字 `{pattern, regex, except, text}`，回 `{hits: [[頭, 尾], …]}`，位置以字元計，不存也不記錄 |
| `POST /api/settings/tool-scan/release` | 解除對話「對外的動作都要核准」`{chat}`。對話的 `scan_hold` 是原因，沒有標記時省略 |
| `POST /api/settings/upstreams/redirect` | redirect 到公有 registry 時的處理：`{ecosystem, name, public_redirect: deny\|next}`，改成 `next` 為放寬 (稽核記 `loosening`) |
| `POST /api/settings/upstreams/credential` | 換一個私有 registry 的憑證：`{name, url, credential}`，`url` 與目前設定的不同時拒絕，不回傳值 |
| `POST /api/repos/remove` | 刪除登記：`{agent, path}` |
| `GET /api/settings/migrations`、`POST …/migrations/apply` | 等待確認的設定遷移、套用 `{name}` |
| `GET /api/auto` | 總覽的看板：執行中的任務回合、其他處理中的任務 (`active`：Thread 的任務、在對話或 session 中接手的)、等待中、執行紀錄、完成序列 |
| `GET /api/mirrors` | mirror 清單 |
| `POST /api/mirrors/delete` | 刪除沒有使用的 mirror：`{project_id}` |
| | 有 repo 登記、workspace 的資料夾仍借用它，或 workspace 掃描不完時拒絕 |
| `GET /api/cleanup` | [自動清理](../configuration.md#cleanup)的每一項：上次的時間、釋放多少、下次的時間，與沒清的原因 |
| `POST /api/cleanup/run` | 立即清理一項：`{item}` (`package_cache`、`build_cache`、`tmp`、`trim`)。不看間隔與大小；超過 10 秒時在背景清完 |
| `GET /api/settings/claude` | 使用者層級的 `CLAUDE.md`、`settings.json` |
| | `statusline`：status line 腳本 |
| | `items`：加入的 Skill、Rule、Plugin 等 |
| | `marketplaces`：登錄的 marketplace |
| `POST /api/settings/claude/save` | 儲存：`{file, text, confirmed}` |
| | `file` 只接受 `memory`、`settings`、`statusline`，不接受路徑 |
| | `statusline` 的 `text` 空白時移除 `hooks/statusline.sh` |
| `POST /api/settings/claude/add` | 取得並預覽，不寫入：`{source, kind?, name?}` |
| `POST /api/settings/claude/add/confirm` | 寫入預覽過的內容：`{token, typed}` |
| `POST /api/settings/claude/remove` | 移除：`{item}` |
| `POST /api/settings/claude/update` | 以追蹤的來源重新取得並預覽，不寫入：`{item}`，以 `/add/confirm` 寫入 |
| `POST /api/settings/claude/marketplaces/add` | 登錄 marketplace：`{source, name?}` |
| `POST /api/settings/claude/marketplaces/remove` | 移除登錄：`{name}` |
| `POST /api/settings/claude/marketplaces/browse` | 取得 `marketplace.json`，列出 plugin 與狀態：`{name}` |
| `GET /api/forwards` | 執行中的轉送 |
| | 永久轉送與 HTTPS 轉送尚未開始時 `active` 為 false，`error` 為最近一次失敗的原因 |
| | HTTPS 轉送另有名稱 `https`，`port` 為 `web.dev_port` |
| `GET /api/forwards/ports` | Environment 容器內 listen 的 port |
| `POST /api/forwards/start` | 開始：`{environment, port, minutes, permanent, host_port?, https?}` |
| | `port` 為容器內的 port；`host_port` 為主機的 port，省略時同 `port`；永久轉送不能指定不同的 `host_port` |
| | `https` 為 HTTPS 名稱，不可與 `host_port` 同時給 |
| `POST /api/forwards/db` | 轉送 db：`{port, minutes, permanent}` |
| `POST /api/forwards/stop` | 停止：`{port, environment?, https?, permanent?}`，`port` 為主機 port；HTTPS 轉送以 `https` 的名稱辨識；Environment 的轉送要帶 `environment`，省略時是 db 的；`permanent: true` 從設定移除永久轉送，省略時只停止暫時轉送 |
| | 不屬於該 Environment 的轉送回錯誤；永久轉送一併從設定移除 (Environment 的 `forwards` 或 `db.forward`) |
| `GET /api/audit/summary?days=` | Prospero 報表的摘要 |
| `GET /api/audit/records?kind=&days=&q=&agent=&outcome=&page=&size=` | Prospero 的逐筆紀錄；`outcome` 為 `all`，或 `failed` (Tool、套件)、`blocked` (網站)、`denied` (套件)，其他組合拒絕 |
| `GET /api/audit/host?days=&q=&category=&origin=&event=&page=&size=` | 主機稽核，可篩選 |
| `GET /api/pending` | 待辦的提醒 |
| `GET /api/logs?service=&lines=` | log |
| `GET /api/learn` | 學習模式的狀態 |
| `POST /api/learn/start` | 開始：`{minutes}` |
| `POST /api/learn/stop` | 結束 |
| `GET /api/learn/review` | 學到的套件、是否可能不完整 (`truncated`)、名稱不合法而略過的 (`skipped`) |
| `POST /api/learn/apply` | 加入勾選的套件：`{packages}` |
| `POST /api/stream` | [即時更新](README.md#即時更新)：`{topics}`，回 `text/event-stream` |
| `GET /api/sessions` | 這個帳號的 session，不含 id 與 token |
| `POST /api/sessions/revoke-others` | 登出其他 session |
| | 兩者由 titania 處理，不經 core |

## 控制通道 (core ⇄ titania)

一行一個 JSON，每行 ≤ 1 MiB。

| 方向 | 內容 |
|---|---|
| core → titania 的第一行 | `init`：帳號、密碼雜湊、TLS 憑證與私鑰 |
| | 自備憑證優先，否則用本機 CA 簽發的 `web.hostname` 憑證 |
| | `web.port`、`web.hostname`、`web.idle_minutes`、`web.max_hours` |
| | titania 再檢查範圍與網域格式，超出時拒絕 init |
| | 憑證的 SAN 不涵蓋 `web.hostname`、私鑰與憑證不配對時拒絕 init |
| titania → core | `{"id", "op", "actor", "args"}` |
| | 同時送出、還沒收到回覆的最多 8 個，其他在 titania 排隊 |
| | 其中慢的 op (寫入、啟動容器或讀 GitLab 的讀取、從 GitHub 或 marketplace 取得) 最多 4 個，其餘名額留給一般讀取 |
| | titania 逾時回 504 也不釋放名額 |
| core → titania | `{"id", "ok": true, "result"}` 或 `{"id", "ok": false, "error"}` |

- **op 不在[權限](README.md#權限)表**：拒絕
- **`actor` 不是 `web.user`**：拒絕
- **容器的 `io.uran.home` label 不是這個資料目錄**：不連線
- **`DOCKER_HOST`、`CONTAINER_HOST` 為未加密的 `tcp://`**：不啟動 WebUI
- **寫入類 op**：先寫主機稽核，寫不進去就拒絕
- **每分鐘超過下表的上限**：回錯誤，不執行
- **同時處理中的請求超過 8 個**：回錯誤 `the core daemon is busy; try again`
- **容器指令：系統、程序、log、報表**：固定參數
    - 服務名稱、行數、紀錄種類只來自列舉
    - 關鍵字與 agent 名稱只作為 `prospero records` 的參數值，不經 shell
    - 只用 daemon 已偵測的容器引擎，結果快取 5 秒
    - agent 容器內的指令以 `PATH=/usr/bin:/bin` 執行，不用 agent 可寫的 `~/.npm-global/bin`、`~/.local/bin`
    - `stats` 只查執行中的 uran 容器
- **容器指令的輸出**：每個指令有時間上限
    - 輸出上限 2 MiB，學習模式的報表 16 MiB
    - 逾時或超過上限時終止整個程序群組，視為失敗
- **容器內的輸出：程序的指令列、log、Prospero**：嚴格解析，格式不符的項目略過
    - 遮蔽秘密、清除控制字元、截斷
    - 截斷：指令 200、log 每行 500 個字元
    - Prospero 紀錄的欄位：`detail` 1000、`name` 300、`outcome` 120、`agent` 64、`group` 32 個字元
    - `URAN_AGENT` 在容器內截到 64 bytes
- **Prospero 紀錄的關鍵字與 agent 篩選**：秘密經 stdin 交給 `prospero records --secrets-stdin`
    - 在無網路、唯讀的一次性容器執行
    - 每個欄位先遮蔽再比對，`total` 也只依遮蔽後的資料計算
    - 不能以關鍵字逐字探測秘密
    - 沒有秘密清單時 prospero 拒絕
- **回覆的核准：`approvals.decide` 帶 `text`**：只用在 `reply` 的核准；先寫稽核，再在同一個 UPDATE 寫入內容、SHA-256 與核准
    - daemon 發出前比對 SHA-256，不符就不發出 (核准改為 `denied`)
    - 核准後立即喚醒 daemon 發出；確定沒送到 GitLab (斷線、限流等) 時每 30 秒重試，到期後停止
- **`approvals.decide` 的稽核**：寫稽核之後核准才失敗 (這之間被其他程序決定、任務取消、內容被改寫) 時，補一筆同欄位加 `result: conflict`
- **draft note：`tasks.drafts`、`tasks.draft_publish`、`tasks.draft_delete`**：經 daemon 的 oberon 連線；GitLab 沒有啟用時回錯誤
    - 專案與 iid 取自任務，不由 titania 提供
    - oberon 的結果嚴格解析，多的欄位視為錯誤；內容遮蔽秘密
- **Agent 的 `CLAUDE.md`：`agents.get`、`agents.file`**：檔案在 agent 可寫的 workspace，core 不在主機讀寫
    - core 在 Environment 的容器內以 `exec` 執行固定的 `sh -c`，`PATH=/usr/bin:/bin`，路徑以參數傳入
    - agent 換成 symlink 也只落在容器看得到的範圍
    - 讀取最多 64 KiB、15 秒
    - 稽核只記內容的 SHA-256
- **GitLab 頁：`gitlab.*`**：經 daemon 的 oberon 連線；GitLab 沒有啟用時回錯誤
    - 專案要在範圍內，core 與 oberon 各檢查一次；`action` 與參數只接受[列出的](gitlab.md#前端-api)
    - 留言與描述照 agent 的規則清洗後才送出
    - oberon 的結果嚴格解析，多的欄位視為錯誤；內容遮蔽秘密
    - 寫入先寫稽核，寫不進去就不送出
- **對話：`chats.*`**：只有 daemon 啟動與停止 claude，titania 不提供指令與參數
    - Agent、任務、對話 id 都重新查主機的紀錄，不採用 titania 的說法
    - 文字只作為 claude 的一個參數，不經 shell
    - 事件存檔前遮蔽秘密、清除控制字元、截斷
    - `chats.diff` 的 repo 要在這個 Agent 登記的清單內，位元組完全相等
    - `chats.file` 在容器內以 agent 的身分讀檔，路徑只作為參數、不經 shell 解讀，能不能顯示依[實際的位置](chats.md#檔案)判斷
    - `chats.files` 只回名稱在不在，不開檔；照字面走出[可以檢視的位置](chats.md#檔案)的路徑不查，回不確定
    - `chats.file_open` 只執行[固定的幾個 App](chats.md#用電腦上的-app-開啟)，先寫稽核；`chats.file_read` 只接受[另一台 uran](../hosts.md) 送來的
    - `chats.threads` 只回這段對話的 Thread
- **權限詢問：`chats.permit`**：`request_id` 要是這段對話還沒回答的詢問 (含先列出的)，輸入的 SHA-256 相符
    - 詢問只接受來自對話所屬 Environment 固定 IP、session id 是主機紀錄中執行中的回合
- **排程：`schedules.*`**：規則見[排程](schedules.md#前端-api)；core 重新檢查 Agent 存在、cron 算得出下一次
    - 回傳的名稱與內容遮蔽秘密；修改時只能改定期排程，不能改喚醒
- **流程：`flows.*`**：規則見[流程](flows.md#前端-api)；core 重新檢查整份流程與 Agent 存在
    - 從對話開始時，拒絕已封存的對話、Thread 與流程的步驟
    - 修改與刪除要帶讀到的版本 (`rev`)，中間被改過就拒絕；步驟的動作只在步驟的狀態相符時接受
    - 回傳的名稱、內容與結果遮蔽秘密
- **大廳：`lobby.*`**：規則見[對話大廳](lobby.md#前端-api)；core 重新檢查大廳開著、Agent 存在、對話屬於這個話題
- **內建規則：`permissions.*`**：規則同 `uran permission`；整批一起存，有一個不合格就全部不改
- **內容掃描：`tool_scan.*`**：規則同 `uran scan`；不接受已存在的名稱與已設定的 Secret，稽核不含要找的內容
- **送出前的審核：`reviews.*`**：規則見[審核](reviews.md#前端-api)；`decide` 只記下決定，`submit` 只接受你看過的版本；內容、範圍與設定都由 core 在送出時重新檢查
- **追認：`confirmations.*`**：規則見[追認](confirmations.md#前端-api)；狀態、對話、能不能送回與不受信任都由 core 重新判斷，不採用 titania 的說法
- **私有 registry：`upstreams.*`**：規則與套用同 `uran package upstream`，憑證存成秘密後不回傳
- **設定遷移：`migrations.apply`**：只套用名稱相符、等待確認的遷移，內容由 core 產生
- **轉送：`forward.*`**：daemon 在 `127.0.0.1:<port>` 監聽
- **給 agent 的 secret：`env_secrets.*`**：規則同 [`uran env secret`](../cli/agents.md#uran-env-secret)；任何回覆、錯誤與稽核都不含值
- **機密檔案：`env_secret_files.*`**：規則同 [`uran env secret-file`](../cli/agents.md#uran-env-secret-file)；任何回覆、錯誤與稽核都不含內容，只有 key 的名稱
- **MCP Server：`mcp.*`**：規則同 [`uran env mcp`](../cli/agents.md#uran-env-mcp)；OAuth 登入只能在終端機
- **SSH 登入：`ssh.*`**：規則同 [`uran ssh`](../cli/ssh.md)
    - `ssh.scan`：主機以 `ssh-keyscan` 連線，每次最多 15 秒；名稱只解析一次，解析到的位址有一個是 loopback、metadata 或 uran 網段就不連線
    - 連不上、解析不到、位址不允許都回同一句錯誤
    - `ssh.add`：私鑰由 core 產生，任何回覆都不含私鑰；同名的已存在時拒絕，不覆寫
    - `ssh.edit`：`host` 改變卻沒有 `host_key` 時拒絕；有多個目的地的 key 不能改 `login`。貼上的私鑰不記錄、不回傳
    - 固定的 host key 就是 `host_key`，不會再抓一次
    - 每條連線以 `exec` 接到 Environment 容器內的 `port`，同 `uran forward`
    - 同時 64 條
    - 暫時的轉送最長 480 分鐘，同時 8 個
    - 暫時的只在 daemon 的記憶體，daemon 重啟就關閉
    - 永久轉送：`permanent: true`，寫進 Environment 的 `forwards`，稽核記 `loosening`
    - daemon 啟動時與每 30 秒依設定恢復或停止永久轉送
    - 主機 port 小於 1024、等於 `web.port` 或已轉送時拒絕；容器 port 不限
    - 主機 port 在所有轉送中唯一，停止以 (Environment、主機 port) 找到那一個
    - 暫時的轉送綁不到主機 port 時拒絕
    - 有 `https` 時由 [umbriel](../architecture.md#https-轉送) 處理，不佔用其他主機 port；名稱在所有轉送中唯一，停止以 (Environment、名稱) 找到那一個
    - HTTPS 轉送綁不到 `web.dev_port`、還在建置時照樣接受，之後再試，原因在 `forward.list` 的 `error`
- **轉送 db：`forward.db`**：預設關閉；`db.enabled = false` 時拒絕
    - 每條連線以 `compose exec -T db` 接到 db 容器的 5432，同 `uran db forward`
    - 暫時的規則同上
    - 永久的只能一個，寫進 `db.forward`，稽核記 `loosening`
    - 停用 db 時一併移除 `db.forward` 並停止轉送
    - WebUI 不顯示 db 的密碼，連線網址以 `uran db url` 取得

| 類別 | core 的每分鐘上限 | 超過時每分鐘另記 |
|---|---|---|
| 讀取 | 1200 | |
| 瀏覽器畫面：`chats.browser` | 2400 | |
| 接手瀏覽器的操作：`chats.browser_input` | 1200 | |
| 啟動容器或讀 GitLab 的讀取：`audit.summary`、`audit.records`、`learn.review`、`claude.market_browse`、`tasks.drafts`、`chats.diff` | 30 | |
| 寫入 | 60 | |
| 抓取 SSH 主機的指紋：`ssh.scan` | 10 | |
| Secret 寫入，含私有 registry 的新增、`env_secrets.set`、`env_secret_files.set` 與貼上 SSH 私鑰 | 5 | |
| 開始對話、送出下一句、立即送出 | 20 | |
| 附加檔案 (`chats.upload`，每段一次) | 900 | |
| GitLab 頁的讀取：`gitlab.list`、`gitlab.item`、`gitlab.milestones`、`gitlab.mine`、`gitlab.watch_list` | 120 | |
| GitLab 頁的寫入：`gitlab.update`、`gitlab.watch` | 30 | |
| 其他帳號登入失敗 | 30 | |
| `web.user` 登入失敗 | 20 | `web_login_failed_suppressed` |
| CSP 回報 | 30 | |
| 登入與登出，含 `web.suppressed` | 120 | `web_session_suppressed` |
| 查看 | 120 | `web_view_suppressed` |

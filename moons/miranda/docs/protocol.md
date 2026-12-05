# 協定

## MCP (agent → miranda)

Streamable HTTP 的 JSON 回應模式：`POST /mcp`，單一 JSON-RPC 2.0 物件 (不接受 batch)。

| method | 說明 |
|---|---|
| `initialize` | protocol 版本 `2025-06-18`、`2025-03-26`、`2024-11-05` |
| `ping` | — |
| `tools/list` | 下表的 24 個 tool |
| `tools/call` | 見下表 |
| notification (沒有 `id`) | 回 202，不處理 |

「等 core」：等待 core 回覆的上限，空白為 15 秒。

| tool | 參數 | 結果 | 等 core |
|---|---|---|---|
| `list_tasks` | `kind` (選用：`mr`、`issue`、`repo`、`user`) | 可 claim 的 (不含指定給別的 agent 的) 與自己 claim 的任務；`new_triggers` 為處理中又被 @ 或再次觸發的次數 | |
| `claim_task` | `id`、`approval_id` (選用) | 完整任務 (含內文)；只能 claim 等待中的任務。不是指定給自己、也不符合自己的 Auto 規則時第一次回傳 `pending_approval` | |
| `complete_task` | `id`、`status` (`done`、`failed`)、`result` (UTF-8 ≤ 64 KiB) | 只能完成自己 claim 的任務 (agent 名稱可偽造，見[架構](../../../docs/architecture.md#task-list)) | |
| `checkout` | `id`、`path` (選用，1..=512 bytes；只限 MR) | GitLab 任務：寫 `CONTEXT.md`，MR 另把 repo 放到 `path` (預設 `gitlab/<group>/<project>/-/mr-<iid>/repo`) 並登記；回傳 `path`、`context`、`repo`、`head`、`created` | 600 秒 |
| `clone` | `project` (id 或 `group/project`，1..=255)、`id` (選用：綁定的任務)、`path` (選用，1..=512 bytes) | clone 預設分支到 `path` (預設 `gitlab/<group>/<project>/-/repo`) 並登記，回傳 `id`、`repo`、`head`、`branch`、`created` | 1300 秒 |
| `fetch_discussion` | `id`、`include_untrusted` (選用) | GitLab 任務 (已 checkout)：`DISCUSSION.md` (trusted 的背景留言)；`include_untrusted` 時另寫 `CONTEXT-untrusted.md` | 600 秒 |
| `comment` | `id`、`body` (1..=64 KiB，不可只有空白)、`new_thread` (選用)、`file`、`line`、`side` (`new`、`old`；選用，行內留言) | GitLab 任務：清洗後以 bot 身分發出，回傳 `note_id` | 60 秒 |
| `review` | `id`、`action` (`approve`、`unapprove`、`request_changes`、`reviewed`)、`body`、`approval_id` (選用) | approve／unapprove 第一次回傳 `pending_approval`；`reviewed` 在留言為 internal 時不送 `body` (回傳 `note`) | 60 秒 |
| `issue_update` | `id`、`add_labels`、`remove_labels` (合計 ≤ 20)、`state` (`close`、`reopen`) | | 60 秒 |
| `mr_update` | `id`、`mr` (選用，≥ 1)、`add_reviewers`、`remove_reviewers` (合計 1..=10，GitLab username 格式) | | 60 秒 |
| `link_repo` | `path` (1..=1024 bytes；core 再檢查去掉 `/workspace/<agent>/` 後 1..=512 bytes)、`project` (1..=255) | 登記 repo，回傳 `id`、`repo` | 60 秒 |
| `push` | `id`、`repo` (自己登記的 repo)、`branch`、`approval_id` (選用) | 改到 CI 設定、force push (`gitlab.force_push = ask`)、別人 MR 的來源分支等需要核准時回傳 `pending_approval` | 1300 秒 |
| `create_mr` | `id`、`branch`、`target_branch` (選用)、`title`、`description` | `iid`、`web_url` | 60 秒 |
| `todo_list` | `all` (選用：含 done) | 自己的 todo：`todo_id`、`text`、`status`、`task_id`、`created`、`updated`；其他 agent 不會列出，但 agent 名稱未認證 (可偽造)，不要放秘密 | |
| `todo_add` | `text` (1..=500 字元，不可只有空白)、`task_id` (選用) | `todo_id` | |
| `todo_update` | `todo_id`、`text`、`status` (`open`、`doing`、`done`) (至少一個) | | |
| `todo_delete` | `todo_id` | | |
| `request_related_mrs` | `id`、`mrs` (1..=20 個 `{project, iid}`)、`reason` (1..=1000 字元)、`approval_id` (選用) | 每個 MR 都符合自己的 Auto 規則時直接處理，否則第一次回傳 `pending_approval`；每個 MR 的 `status` (`claimed`、`held_by` (另有 `agent`、`sessions`)、`held`、`failed`) 與 `task_id` | 1300 秒 |
| `read_mr` | `project` (id 或 `group/project`，1..=255)、`iid`、`approval_id` (選用) | `{untrusted: true, note, merge_request}`：描述、討論、檔案差異；範圍外的 MR 依設定回傳 `pending_approval` 或錯誤 | 600 秒 |
| `list_agents` | (無) | `[{name, environment, claimed_tasks, sessions: [{session, kind, task}]}]` | |
| `transfer_task` | `id`、`to` (agent 名稱) | `{id, claimed_by}`；對方沒有執行中的 session 且規則不符時回傳 `pending_approval` | 60 秒 |
| `request_forward` | `port` (1024..=65535)、`reason` (1..=1000 字元) | `status: forwarded` (這個 Environment 已轉送)，或 `pending_approval`；別的 Environment 已轉送時為錯誤 | |
| `request_package` | `ecosystem` (`npm`、`nuget`、`pypi`)、`name` (1..=214 bytes)、`reason` (1..=1000 字元) | `status: allowed` (已在白名單)，或 `pending_approval`；Environment 關閉申請時為錯誤 | |
| `approval_status` | `approval_id` | `status` (`pending`、`approved`、`denied`、`expired`、`used`) | |

| 入口檢查 | 失敗時 |
|---|---|
| 有 `Origin` header | 403 |
| `Content-Type` 不是 `application/json` | 415 |
| `X-Uran-Agent` 缺少、重複或不合法 (`[a-z][a-z0-9-]{0,31}`) | 400 |
| `X-Uran-Session` 重複，或有值但不是 16 個小寫 hex (含未展開的 `${URAN_SESSION}`)；沒有時視為空字串 | 400 |
| body 超過 256 KB | 413 |
| `GET`、`DELETE` | 405 |
| 未知的 method、tool、參數欄位 | JSON-RPC error |

## hook (agent → miranda)

`POST /hook`：Claude Code 的 hook (`/opt/uran/hooks/report`) 回報的用量 ([uran 架構](../../../docs/architecture.md#用量回報-hook))。入口檢查同 `/mcp` (Origin、Content-Type、`X-Uran-Agent`、`X-Uran-Session`、body 上限)。

| 欄位 | 規則 |
|---|---|
| `kind` | `tool` (PostToolUse)、`tool_failure` (PostToolUseFailure)：必須有 `tool`、不可有 `model`；`turn` (Stop、SubagentStop)：不可有 `tool`、`skill` |
| `tool`、`skill`、`model` | 選用；1..=128 個 `[A-Za-z0-9_.:@/-]` |
| `input_tokens`、`output_tokens`、`cache_read_tokens`、`cache_creation_tokens` | 選用，0..=10^9 的整數 |
| 其他欄位、重複的 key、型別不符 | 400 |

| 結果 | 回應 |
|---|---|
| 格式不符 | 400 |
| core 收下 (含超過每分鐘上限而丟棄的) | 204 |
| core 沒有連線或拒絕 | 503 |

## 控制通道 (miranda ↔ core)

一行一個 JSON，每行上限 1 MiB；超過、非 UTF-8 或格式錯誤時中斷連線。core 在「等 core」的上限內沒有回覆時，tool 結果為錯誤 (`isError: true`)。

```
miranda → core  {"id":1,"op":"claim_task","agent":"main","session":"0123456789abcdef","args":{"id":3}}
core → miranda  {"id":1,"ok":true,"result":{…}}
                {"id":1,"ok":false,"error":"task 3 is not queued"}
```

`session` 為 `X-Uran-Session` 的值 (沒有時為空字串)；`POST /hook` 以 op `hook_event` 轉送 (args 為上表的欄位)。

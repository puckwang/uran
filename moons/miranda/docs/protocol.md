# 協定

## MCP (agent → miranda)

Streamable HTTP 的 JSON 回應模式：`POST /mcp`，單一 JSON-RPC 2.0 物件，不接受 batch。

| method | 說明 |
|---|---|
| `initialize` | protocol 版本 `2025-06-18`、`2025-03-26`、`2024-11-05` |
| `ping` | — |
| `tools/list` | 下表的 24 個 tool |
| `tools/call` | 見下表 |
| 沒有 `id` 的 notification | 回 202，不處理 |

「等 core」：等待 core 回覆的上限，空白為 15 秒。

| tool | 參數 | 結果 | 等 core |
|---|---|---|---|
| `list_tasks` | `kind`：選用，`mr`、`issue`、`repo`、`user` | 可 claim 的與自己 claim 的任務 | |
| | | 前者不含指定給別的 agent 的 | |
| | | `new_triggers`：處理中又被 @ 或再次觸發的次數 | |
| `claim_task` | `id` | 完整任務，含內文 | |
| | `approval_id`：選用 | 只能 claim 等待中的任務 | |
| | | 不是指定給自己、也不符合自己的 Auto 規則時，第一次回傳 `pending_approval` | |
| `complete_task` | `id` | 只能完成自己 claim 的任務 | |
| | `status`：`done`、`failed` | agent 名稱可偽造，見[架構](../../../docs/architecture.md#task-list) | |
| | `result`：UTF-8 ≤ 64 KiB | | |
| `checkout` | `id` | GitLab 任務：寫 `CONTEXT.md` | 600 秒 |
| | `path`：選用，1..=512 bytes，只限 MR | MR 另把 repo 放到 `path` 並登記 | |
| | | `path` 預設 `gitlab/<group>/<project>/-/mr-<iid>/repo` | |
| | | 回傳 `path`、`context`、`repo`、`head`、`created` | |
| `clone` | `project`：id 或 `group/project`，1..=255 | clone 預設分支到 `path` 並登記 | 1300 秒 |
| | `id`：選用，綁定的任務 | `path` 預設 `gitlab/<group>/<project>/-/repo` | |
| | `path`：選用，1..=512 bytes | 回傳 `id`、`repo`、`head`、`branch`、`created` | |
| `fetch_discussion` | `id` | 已 checkout 的 GitLab 任務：`DISCUSSION.md` 放 trusted 的背景留言 | 600 秒 |
| | `include_untrusted`：選用 | `include_untrusted` 時另寫 `CONTEXT-untrusted.md` | |
| `comment` | `id` | GitLab 任務：清洗後以 bot 身分發出 | 60 秒 |
| | `body`：1..=64 KiB，不可只有空白 | 回傳 `note_id` | |
| | `new_thread`：選用 | | |
| | `file`、`line`、`side`：選用，行內留言 | | |
| | `side`：`new`、`old` | | |
| `review` | `id`、`action` | `approve`、`unapprove` 第一次回傳 `pending_approval` | 60 秒 |
| | `action`：`approve`、`unapprove`、`request_changes`、`reviewed` | `gitlab.approval.approve = auto` 時直接送出 | |
| | `body`：選用，≤ 64 KiB。留言設為 internal 時 `reviewed` 不送 `body`，也不檢查長度 | `request_changes` 以「要求修改」留言發出，需要 `allow.comment` | |
| | `approval_id`：選用，只對 `approve`、`unapprove` 有作用，`reviewed` 帶了會拒絕 | `allow.approve` 開啟時，`request_changes` 另撤回 bot 的 approve | |
| | | 撤回不需核准，失敗時忽略 | |
| | | `reviewed` 在留言為 internal 時改送固定文字，有 `body` 時回傳 `note` | |
| `issue_update` | `id` | | 60 秒 |
| | `add_labels`、`remove_labels`：合計 ≤ 20 | | |
| | `state`：`close`、`reopen` | | |
| `mr_update` | `id` | 設定 MR 的 reviewer | 60 秒 |
| | `mr`：選用，≥ 1 | `mr` 只能是任務本身的 MR 或這個任務開的 MR | |
| | `add_reviewers`、`remove_reviewers`：合計 1..=10，GitLab username 格式 | `add_reviewers` 只能是信任名單的人或 bot | |
| `link_repo` | `path`：1..=1024 bytes | 登記 repo，回傳 `id`、`repo` | 60 秒 |
| | core 再檢查去掉 `/workspace/<agent>/` 後 1..=512 bytes | | |
| | `project`：1..=255 | | |
| `push` | `id`、`branch` | 需要核准時回傳 `pending_approval` | 1300 秒 |
| | `repo`：自己登記的 repo | 改到 CI 設定，`gitlab.approval.push_ci = auto` 時不需要 | |
| | `approval_id`：選用 | 空專案的第一次 push | |
| | | 超過 50 個 commit 或 50 MB | |
| | | force push，`gitlab.force_push = ask` 時 | |
| | | 別人 MR 的來源分支 | |
| `create_mr` | `id`、`branch`、`title`、`description` | `iid`、`web_url` | 60 秒 |
| | `target_branch`：選用 | | |
| `todo_list` | `all`：選用，含 done | 自己的 todo：`todo_id`、`text`、`status`、`task_id`、`created`、`updated` | |
| | | 其他 agent 不會列出 | |
| | | agent 名稱未認證、可偽造，不要放秘密 | |
| `todo_add` | `text`：1..=500 字元，不可只有空白 | `todo_id` | |
| | `task_id`：選用 | | |
| `todo_update` | `todo_id` | | |
| | `text`、`status`，至少一個 | | |
| | `status`：`open`、`doing`、`done` | | |
| `todo_delete` | `todo_id` | | |
| `request_related_mrs` | `id` | 每個 MR 都符合自己的 Auto 規則時直接處理 | 1300 秒 |
| | `mrs`：1..=20 個 `{project, iid}` | 否則第一次回傳 `pending_approval` | |
| | `reason`：1..=1000 字元 | 每個 MR 的 `status` 與 `task_id` | |
| | `approval_id`：選用 | `status`：`claimed`、`held_by`、`held`、`failed` | |
| | | `held_by` 另有 `agent`、`sessions` | |
| `read_mr` | `project`：id 或 `group/project`，1..=255 | `{untrusted: true, note, merge_request}`：描述、討論、檔案差異 | 600 秒 |
| | `iid` | 範圍外的 MR 依設定回傳 `pending_approval` 或錯誤 | |
| | `approval_id`：選用 | | |
| `read_threads` | `id` | `{untrusted: true, note, threads}` | 600 秒 |
| | | `threads`：`discussion_id`、`by_bot`、`resolvable`、`resolved`、`file`、`line`、`replies`、`notes` | |
| `resolve_thread` | `id`：MR 任務 | `{discussion_id, resolved}` | 60 秒 |
| | `discussion_id`：1..=64 個 hex 字元 | 只能處理 bot 開的 thread | |
| | `resolved`：選用，預設 `true`，`false` 為重新開啟 | | |
| `mr_versions` | `id`：MR 任務 | `{untrusted: true, note, versions}` | 600 秒 |
| | `from`、`to`：選用，版本 id，兩個都給或都不給 | 都不給：版本清單；都給：兩次 push 之間的 `diffs` | |
| `read_issue` | `project`：id 或 `group/project`，1..=255 | `{untrusted: true, note, issue}`：標題、label、描述、公開留言 | 600 秒 |
| | `iid` | 只限範圍內；機密 Issue 拒絕，internal note 不回傳 | |
| `read_reports` | `id`：MR 任務 | `{untrusted: true, note, reports}`：最新 pipeline 的狀態、coverage、各 suite 的數字、失敗的測試 | 600 秒 |
| | | 沒有 pipeline 時 `pipeline: null` | |
| `search_code` | `project`：id 或 `group/project`，1..=255 | `{untrusted: true, note, search}`：最多 50 筆 `path`、`line`、`data` | 600 秒 |
| | `query`：2..=200 字元，不可有控制字元 | 只限範圍內，搜尋預設分支 | |
| `list_agents` | 無 | `[{name, environment, claimed_tasks, sessions: [{session, kind, task}]}]` | |
| `transfer_task` | `id` | `{id, claimed_by}` | 60 秒 |
| | `to`：agent 名稱 | 對方沒有執行中的 session 且規則不符時，回傳 `pending_approval` | |
| `request_forward` | `port`：1024..=65535 | `status: forwarded`：這個 Environment 已轉送 | |
| | `reason`：1..=1000 字元 | 或 `pending_approval` | |
| | | 別的 Environment 已轉送時為錯誤 | |
| | | `port` 是 `web.port` 時為錯誤 | |
| `request_approval` | `question`：1..=1000 字元 | `pending_approval` | |
| | `task_id`：選用 | 等待中的 `ask` 超過 3 個、任務不是自己 claim 中的時為錯誤 | |
| `request_package` | `ecosystem`：`npm`、`nuget`、`pypi` | `status: allowed`：已在白名單 | |
| | `name`：1..=214 bytes | 或 `pending_approval` | |
| | `reason`：1..=1000 字元 | Environment 關閉申請時為錯誤 | |
| `approval_status` | `approval_id` | `status`：`pending`、`approved`、`denied`、`expired`、`used` | |

| 入口檢查 | 失敗時 |
|---|---|
| 有 `Origin` header | 403 |
| `Content-Type` 不是 `application/json` | 415 |
| `X-Uran-Agent` 缺少、重複，或不符合 `[a-z][a-z0-9-]{0,31}` | 400 |
| `X-Uran-Session` 重複 | 400 |
| `X-Uran-Session` 有值但不是 16 個小寫 hex，含未展開的 `${URAN_SESSION}` | 400 |
| body 超過 256 KiB | 413 |
| `GET`、`DELETE` | 405 |
| 未知的 method、tool、參數欄位 | JSON-RPC error |

- 沒有 `X-Uran-Session` 時視為空字串。

## hook (agent → miranda)

`POST /hook`：Claude Code 的 hook `/opt/uran/hooks/report` 回報的用量 ([uran 架構](../../../docs/architecture.md#用量回報-hook))。入口檢查同 `/mcp`：Origin、Content-Type、`X-Uran-Agent`、`X-Uran-Session`、body 上限。

| 欄位 | 規則 |
|---|---|
| `kind` | `tool`：PostToolUse；`tool_failure`：PostToolUseFailure |
| | 都要有 `tool`、不可有 `model` |
| | `turn`：Stop、SubagentStop，不可有 `tool`、`skill` |
| `tool`、`skill`、`model` | 選用，1..=128 個 `[A-Za-z0-9_.:@/-]` |
| `input_tokens`、`output_tokens`、`cache_read_tokens`、`cache_creation_tokens` | 選用，0..=10^9 的整數 |
| 其他欄位、重複的 key、型別不符 | 400 |

| 結果 | 回應 |
|---|---|
| 格式不符 | 400 |
| core 收下，含超過每分鐘上限而丟棄的 | 204 |
| core 沒有連線或拒絕 | 503 |

## 控制通道 (miranda ↔ core)

一行一個 JSON，每行上限 1 MiB。超過、非 UTF-8 或格式錯誤時中斷連線。core 在「等 core」的上限內沒有回覆時，tool 結果為錯誤 `isError: true`。

```
miranda → core  {"id":1,"op":"claim_task","agent":"main","session":"0123456789abcdef","args":{"id":3}}
core → miranda  {"id":1,"ok":true,"result":{…}}
                {"id":1,"ok":false,"error":"task 3 is not queued"}
```

`session` 是 `X-Uran-Session` 的值。`POST /hook` 以 op `hook_event` 轉送，args 是上表的欄位。

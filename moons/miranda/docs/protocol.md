# 協定

## MCP (agent → miranda)

Streamable HTTP 的 JSON 回應模式：`POST /mcp`，單一 JSON-RPC 2.0 物件 (不接受 batch)。

| method | 說明 |
|---|---|
| `initialize` | protocol 版本 `2025-06-18`、`2025-03-26`、`2024-11-05` |
| `ping` | — |
| `tools/list` | 下表的 15 個 tool |
| `tools/call` | 見下表 |
| notification (沒有 `id`) | 回 202，不處理 |

「等 core」：等待 core 回覆的上限，空白為 15 秒。

| tool | 參數 | 結果 | 等 core |
|---|---|---|---|
| `list_tasks` | `kind` (選用：`mr`、`issue`、`repo`、`user`) | 可 claim 的與自己 claim 的任務；`new_triggers` 為處理中又被 @ 或再次觸發的次數 | |
| `claim_task` | `id` | 完整任務 (含內文)；只能 claim 等待中的任務 | |
| `complete_task` | `id`、`status` (`done`、`failed`)、`result` (UTF-8 ≤ 64 KiB) | 只能完成自己 claim 的任務 (agent 名稱可偽造，見[架構](../../../docs/architecture.md#task-list)) | |
| `checkout` | `id` | GitLab 任務：寫 `CONTEXT.md`，MR 另把 repo 放到任務的 slot；回傳 `path`、`context`、`repo`、`head`、`lease`、`bundle`、`update` | 600 秒 |
| `clone` | `project` (id 或 `group/project`，1..=255)、`id` (選用：綁定的任務) | clone 預設分支到 slot，回傳 `id`、`lease`、`repo`、`path`、`head`、`branch`、`bundle` | 1300 秒 |
| `release_clone` | `lease` (32 字元) | 歸還 slot 的權杖 | |
| `fetch_discussion` | `id`、`include_untrusted` (選用) | GitLab 任務 (已 checkout)：`DISCUSSION.md` (trusted 的背景留言)；`include_untrusted` 時另寫 `CONTEXT-untrusted.md` | 600 秒 |
| `comment` | `id`、`body` (1..=64 KiB，不可只有空白)、`new_thread` (選用)、`file`、`line`、`side` (`new`、`old`；選用，行內留言) | GitLab 任務：清洗後以 bot 身分發出，回傳 `note_id` | 60 秒 |
| `review` | `id`、`action` (`approve`、`unapprove`、`request_changes`)、`body`、`approval_id` (選用) | approve／unapprove 第一次回傳 `pending_approval` | 60 秒 |
| `issue_update` | `id`、`add_labels`、`remove_labels` (合計 ≤ 20)、`state` (`close`、`reopen`) | | 60 秒 |
| `mr_update` | `id`、`mr` (選用，≥ 1)、`add_reviewers`、`remove_reviewers` (合計 1..=10，GitLab username 格式) | | 60 秒 |
| `link_repo` | `path` (1..=512)、`project` (1..=255) | | 60 秒 |
| `push` | `id`、`repo` (自己資料夾內的 repo)、`branch`、`approval_id` (選用) | 改到 CI 設定時回傳 `pending_approval` | 1300 秒 |
| `create_mr` | `id`、`branch`、`target_branch` (選用)、`title`、`description` | `iid`、`web_url` | 60 秒 |
| `approval_status` | `approval_id` | `status` (`pending`、`approved`、`denied`、`expired`、`used`) | |

| 入口檢查 | 失敗時 |
|---|---|
| 有 `Origin` header | 403 |
| `Content-Type` 不是 `application/json` | 415 |
| `X-Uran-Agent` 缺少、重複或不合法 (`[a-z][a-z0-9-]{0,31}`) | 400 |
| body 超過 256 KB | 413 |
| `GET`、`DELETE` | 405 |
| 未知的 method、tool、參數欄位 | JSON-RPC error |

## 控制通道 (miranda ↔ core)

一行一個 JSON，每行上限 1 MiB；超過、非 UTF-8 或格式錯誤時中斷連線。core 在「等 core」的上限內沒有回覆時，tool 結果為錯誤 (`isError: true`)。

```
miranda → core  {"id":1,"op":"claim_task","agent":"main","args":{"id":3}}
core → miranda  {"id":1,"ok":true,"result":{…}}
                {"id":1,"ok":false,"error":"task 3 is not queued"}
```

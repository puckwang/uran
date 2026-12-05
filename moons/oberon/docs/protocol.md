# 控制通道 (oberon ↔ core)

core 以 `exec -i uran-oberon /oberon control` 連到容器內的 unix socket (`/tmp/oberon/control.sock`，0600)。

| 規則 | 內容 |
|---|---|
| 連線 | 一次只有一條；已有連線時新的連線直接關閉 |
| 格式 | 一行一個 JSON，每行上限 1 MiB；超過、非 UTF-8 或格式錯誤即中斷連線 |
| 開始 | core 先送 `init`；連線中斷時 oberon 丟棄設定與 token，等下一次 `init` |
| 每個 op | 以 GitLab API 重新確認專案在範圍內 (id、路徑或群組，且不在排除的專案與群組)、repo 網址在設定的 GitLab 之下，並再檢查一次對應的 `allow` 開關 (`read_mr` 的範圍外讀取例外，見下表) |

| 方向 | 格式 |
|---|---|
| core → oberon 請求 | `{"id":N,"op":"…","args":{…}}` |
| oberon → core 回覆 | `{"id":N,"ok":true,"result":…}` 或 `{"id":N,"ok":false,"error":"…"}` |
| oberon → core 事件 | `{"event":"new_task","seq":S,"task":{…}}`；`{"event":"poll","report":{…}}`、`{"event":"api","calls":[…],"dropped":N}` (不需確認) |
| core → oberon 確認 | `{"ack":S,"ok":true\|false,"state":…,"reply":…}`：`state` 為任務的狀態 label (省略為 `queued`)，`reply` 為 core 的固定通知 (選用) |

## 請求

| op | args | result |
|---|---|---|
| `init` | `url`、`token`、`trusted_users`、`bot_username`、`branch_prefix`、`scope` (`project_ids`、`project_paths`、`groups`，不可全空；選用 `exclude_project_ids`、`exclude_project_paths`、`exclude_groups`，各最多 100，優先於範圍)、`allow` (`review_mr`、`process_issue`、`comment`、`issue_update`、`clone`、`push`、`create_mr`、`approve`，缺一即拒絕；`mr_update` 選用，預設 `false`；`create_mr` 需要 `push`)、`mr`、`issue` (`label`、`allow_untrusted_creators`)、`keep_repo_claude` (`claude_md`、`claude_dir`、`mcp`)、`poll_secs` (60..3600)、`since`、`internal_notes`、`state_labels`、`force_push_branches` (選用；可以 force push 的分支 pattern，`*` 萬用字元，最多 100，空或省略為一律不可) | `{}`。先以 `GET /user` 確認 token 的擁有者等於 `bot_username` (大小寫不分)，不同或讀不到時拒絕；驗證失敗時 core 中斷連線並重試 |
| `checkout` | `agent`、`kind` (`mr`、`issue`)、`project_id`、`iid`、`note_id` (選用：觸發的留言)、`repo` (MR 必填、Issue 不可：agent 資料夾內的相對路徑，core 的預設為 `gitlab/<group>/<project>/-/mr-<iid>/repo`) | `path`、`context` (agent 容器內的路徑)；MR 另有 `repo` (容器內路徑)、`head`、`created` (`false`：已存在的同一個專案的 repo，沒有改動) |
| `fetch_discussion` | 同 `checkout` (必須已 checkout；不帶 `repo`)、`include_untrusted` | `discussion` (`DISCUSSION.md`)、`untrusted` (`CONTEXT-untrusted.md`，`include_untrusted` 時) |
| `resolve_project` | `project` (id 或 `group/project`) | `project_id`、`path`；必須在範圍內、repo 網址在設定的 GitLab 之下 (需要 `allow.clone`) |
| `clone` | `agent`、`project_id`、`repo` (同 `checkout`；core 的預設為 `gitlab/<group>/<project>/-/repo`) | `project_id`、`project`、`branch`、`repo`、`head`、`created`；預設分支交付到 `repo` (處理同 `checkout` 的 MR，沒有 `CONTEXT.md`) |
| `mr_info` | `project` (id 或 `group/project`)、`iid` | `project_id`、`path`、`iid`、`state`、`author` (建立者；不合法的 username 為空字串)、`title` (清除控制字元、≤ 150 字元)、`web_url` (設定的 GitLab 之下，否則空字串)、`sha` (HEAD，不合法時 `null`)、`changes` (變更的檔案數，GitLab 的 `changes_count`，同輪詢事件：字串 (例如 `"1000+"`)、清除控制字元、≤ 16 字元，尚未計算時 `null`；core 依 `gitlab.mr.max_changed_files`、`large_mr` 判斷)。範圍與 repo 網址檢查同 `resolve_project`；需要 `allow.review_mr` |
| `read_mr` | `project` (id 或 `group/project`)、`iid`、`out_of_scope` (選用：使用者已核准讀範圍外的 MR；只要 bot 看得到、repo 網址在設定的 GitLab 之下、未被排除) | `project_id`、`path`、`in_scope`、`iid`、`state`、`author`、`title`、`description` (≤ 64 KiB)、`source_branch`、`target_branch`、`sha`、`web_url`、`discussions` (非系統留言：`author`、`created_at`、`file`、`body` ≤ 8 KiB)、`diffs` (`old_path`、`new_path`、`new_file`、`deleted_file`、`renamed_file`、`diff` ≤ 32 KiB)、`truncated` (合計超過約 512 KiB 時停止加入)。文字清除控制字元；需要 `allow.review_mr` |
| `comment` | `kind`、`project_id`、`iid`、`body` (core 已清洗，≤ 512 KiB)、`position` (選用，只限 MR：`path`、`line`、`side` `new`\|`old`)、`reply_to` (選用：回在這則留言的 thread；不可與 `position` 同時)、`context_note` (選用：觸發任務的留言) | `note_id`。新的 thread 或行上留言時，`context_note` 所在的 thread 是 internal (或查不到) 就一律 internal |
| `review` | `project_id`、`iid`、`action`：<br>• `approve`、`unapprove`：需 `allow.approve` (core 已確認使用者核准)；`expect_sha` (approve 必填：核准時的 MR HEAD，不同即拒絕)；不可帶 `body`<br>• `reviewed`：需 `allow.comment`；`body` 必填 (core 已清洗，≤ 512 KiB)；不可帶 `expect_sha`。先 `GET …/draft_notes` 列出 bot 在這個 MR 殘留的 draft 並逐一 `DELETE …/draft_notes/:draft_note_id` (刪除失敗即中止)，再 `POST …/draft_notes` (`note`) 後 `POST …/draft_notes/bulk_publish` (`{"reviewer_state": "reviewed"}`：送出審查並把 bot 的 reviewer 狀態設為 Reviewed；bot 不是 reviewer 時 GitLab 忽略這個欄位)；送出失敗時 `DELETE` 剛建立的 draft (回傳錯誤) | `action`、`sha` (目前的 MR HEAD) |
| `mr_head` | `project_id`、`iid` | `sha` (core 以此綁定 approve 的核准) |
| `set_state` | `kind`、`project_id`、`iid`、`state` (`queued`、`awaiting-approval`、`reviewing`、`working`、`done`、`needs-human`、`cancelled`、`declined`、`expired`、`skipped`)、`reply` (選用：core 的固定通知，需要 `allow.comment`)、`reply_to` (選用) | `state`；`state_labels` 開啟時加上 `agent::<state>`、移除其他 `agent::` label (範圍內才可以) |
| `issue_update` | `project_id`、`iid`、`add_labels`、`remove_labels` (合計 ≤ 20，必須已存在)、`state` (`close`、`reopen`，選用) | `updated` |
| `mr_update` | `project_id`、`iid`、`add_reviewers`、`remove_reviewers` (合計 1..=10；只能是 MR 的信任名單內的人或 bot，oberon 再檢查一次；需要 `allow.mr_update`) | `reviewers` (設定後的人數)；保留其他既有的 reviewer |
| `push` | `agent`、`project_id`、`repo` (agent 資料夾內的相對路徑；core 確認是這個 agent 登記的 repo)、`branch`、`secret_digests` (`len`、`rk`、`sha256`；`rk` 為 mod 2^32、base 257 的 rolling hash)、`allow_ci`、`allow_large` (選用：使用者已核准空專案的第一次 push 或超過一般上限)、`expect_head` (選用)、`allow_force` (選用：不是 fast-forward 也 push)、`expect_replaces` (選用：核准時 GitLab 上的分支，不同即拒絕)、`allow_foreign` (選用：使用者已核准推到別人開的 MR 的來源分支) | 見下表 |
| `create_mr` | `project_id`、`branch` (bot 前綴、已存在)、`target_branch` (選用，預設為預設分支)、`title`、`description` (core 已清洗) | `iid`、`web_url` |

`push` 的結果：

| 情況 | result |
|---|---|
| 已 push | `branch`、`head`、`commits`、`new_branch`、`ci_files`、`forced` |
| 需要核准 (不 push) | `needs_approval`、`reasons`、`head`、`commits`、`bytes`、`ci_files`、`ci_primary`、`replaces` (force 時被覆蓋的 commit，否則 `null`)、`foreign_mr`、`foreign_author` (別人開的 MR 的 iid 與作者，否則 `null`) |

| `reasons` | 條件 |
|---|---|
| `ci` | 改到 CI 且 `allow_ci = false` |
| `initial` | 空專案 (預設分支還不存在) 的第一次 push |
| `large` | 超過 50 個 commit 或 50 MB；核准後的絕對上限 5000 個 commit、500 MB |
| `force` | 既有分支不是祖先、分支符合 `force_push_branches`，且 `allow_force = false` (不符合 pattern 時直接拒絕) |
| `foreign` | 分支有不是 bot 開的開啟中 MR (同一個專案的來源分支；fork 的 MR、不合法的作者名稱直接拒絕)，且 `allow_foreign = false`。這時不要求 `branch_prefix`，仍不可是預設分支 |

`ci_primary`：`ci_files` 中的 CI 設定本身，根設定 (自訂的 `ci_config_path` 或 `.gitlab-ci.yml`) 在前，其次是 `.gitlab-ci.yml` 與 `local:` 引用的檔案；core 排在核准摘要最前面。

## 事件

| 欄位 | 說明 |
|---|---|
| `source` | `gitlab` |
| `kind` | `mr` 或 `issue` |
| `project_id`、`iid`、`todo_id` | 數字 |
| `path` | 專案路徑 (`group/project`)：core 依此檢查群組範圍 |
| `note_id` | 被 @ 的留言 (可省略) |
| `author` | 觸發者的 username (在 `trusted_users`) |
| `creator` | MR 或 Issue 的建立者 (不在 `trusted_users` 時只在 `allow_untrusted_creators` 下送出) |
| `title` | 單行、最多 150 字元、已清除控制字元 |
| `label_event` | label 觸發：加 label 的事件 id (此時 `todo_id` 為 0) |
| `head_sha` | label 觸發的 MR：審查的 commit；core 依此去重 (新的 commit 是新的任務) |
| `changes`、`mr_sha` | MR：變更的檔案數 (`changes_count`) 與目前的 HEAD；core 依 `gitlab.mr.max_changed_files`、`large_mr` 判斷 |
| `web_url` | 只保留設定的 GitLab 之下的網址，其他為空字串 |

core 寫入 Task List (或已存在、併入進行中的任務、依設定略過) 後回 `ok: true`，oberon 才把 To-Do 標為 done，並依 `state`、`reply` 標示狀態與回覆；30 秒內沒有確認視為失敗，下次輪詢重送。

### GitLab API 呼叫 (`api`)

oberon 記錄每個 GitLab API 呼叫，每 5 秒送出一次 (core 寫進主機稽核 `gitlab_api`)。沒有連線時留到下次 (最多 2000 筆，超過時丟掉最舊的並計入 `dropped`)；一行最多 500 筆，超過時分成多行。core 收到格式不對、未知欄位或超過 500 筆時中斷連線。

| 欄位 | 說明 |
|---|---|
| `calls` | `[{ts_ms, method, path, status, ms}]`：`method` 為 `GET`、`POST`、`PUT`、`DELETE`、`HEAD`；`path` 為 `/` 開頭、不含 query (`?` 之後捨棄)、≤ 512 字元的可見 ASCII；`status` 為 HTTP 狀態碼 (連線失敗為 0)；`ms` 為耗時。不含 body 與 token |
| `dropped` | 上次送出後丟掉的筆數 (core 寫 `gitlab_api_dropped`) |

### 輪詢結果 (`poll`)

每次輪詢後送出一次 (連線中斷時丟棄)。core 寫入 `state/gitlab-poll.json` 給 `uran status`，略過的 To-Do 與錯誤 (改變時) 寫進 daemon.log；格式不對、未知欄位或略過超過 100 筆時中斷連線。

| 欄位 | 說明 |
|---|---|
| `ok`、`error` | 輪詢是否成功；失敗時的錯誤 (GitLab 的路徑與狀態碼，不含 token) |
| `todos`、`tasks` | 待處理的 To-Do 數、這次交給 core 並確認的任務數 |
| `skipped` | 這次新略過的 To-Do (每個只回報一次，收到新的 `init` 後重新回報)：`todo_id`、`reason`、`kind` (`mr`、`issue`、`other`)、`project`、`iid`、`user` (觸發者)；最多 100 筆 |

| `reason` | 說明 (條件見[輪詢](architecture.md#輪詢)) |
|---|---|
| `action` | 不是會處理的類型 |
| `disabled` | 該類型關閉 (`allow.review_mr`、`process_issue`) |
| `scope` | 專案不在範圍內 |
| `untrusted_trigger` | 觸發者不在 `trusted_users` (bot 本身也依名單判斷) |
| `before_since` | 早於 `since` |
| `role` | 觸發者在專案不是 Developer 以上，或 token 讀不到成員；之後不再重查，直到下一次 `init` |
| `untrusted_creator` | 建立者不在 `trusted_users`，且不允許不受信任的建立者；同上不再重查 |
| `draft`、`excluded`、`confidential`、`too_many_events`、`rate_limited` | label 觸發的略過 (草稿 MR、`skip-ai`、機密 Issue、label 事件 500 筆以上無法確認觸發者、每小時超過 20 個)；`todo_id` 為 0 |

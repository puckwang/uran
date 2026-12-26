# 協定

## MCP (agent → miranda)

Streamable HTTP 的 JSON 回應模式：`POST /mcp`，單一 JSON-RPC 2.0 物件，不接受 batch。

| method | 說明 |
|---|---|
| `initialize` | protocol 版本 `2025-06-18`、`2025-03-26`、`2024-11-05` |
| `ping` | — |
| `tools/list` | 下表的 68 個 tool 與 `permission_prompt`；指揮用的 7 個 (`spawn_thread`、`message_thread`、`stop_thread`、`read_thread`、`list_threads`、`close_thread`、`approve_request`) 只在 core 的 `agent_modes` 回報 Agent 開了 `coordinate` 時列出，Thread 互傳訊息的 3 個 (`list_peers`、`send_peer`、`read_peers`) 只在它回報 `peers` 為 `true` 時列出，交接檔案的 2 個 (`share_files`、`list_handoffs`) 只在它回報 `handoff` 為 `true` 時列出，`notify_user` 只在它回報 `notify` 為 `true` 時列出；core 拒絕或格式不對時不列；core 沒連線 (先等最多 15 秒) 或 5 秒內沒回覆時，沿用這個 session 上次的清單，沒有時全部列出 (能不能用由 core 在每次呼叫時檢查) |
| `tools/call` | 見下表 |
| 沒有 `id` 的 notification | 回 202，不處理 |

「等 core」：等待 core 回覆的上限，空白為 15 秒。

core 沒連線 (daemon 重啟、更新) 時，`tools/call` 先等它重新連上，最多 45 秒，再送出；等不到時回覆原因，並說明沒有送出。請求送出後才斷線時，只查詢的 op (`list_*`、`read_issue`、`search_code` 等，見 `READ_OPS`) 再送一次；其他的不重送，回覆說明可能已經執行、先確認狀態。`/hook` 與 `/quota` 不等，立即回 503。

合併的 tool：miranda 取出選擇參數，以下表的 op 交給 core (core 的權限、核准、稽核與 hook 之外的紀錄都用 op)。op 的名稱不是 tool，直接呼叫時拒絕；選擇參數必須是表中的字串，其餘參數依該 op 檢查。

| tool | 選擇參數 | op |
|---|---|---|
| `checklist` | `action`：`gen`、`tag`、`list` | `checklist_gen`、`checklist_tag`、`checklist_list` |
| `gitlab_list` | `kind`：`projects`、`mrs`、`issues`、`branches`、`pipelines`、`labels` | `list_projects`、`list_mrs`、`list_issues`、`list_branches`、`list_pipelines`、`list_labels`；只收該 kind 的篩選 |

分頁：`read_threads`、`read_reports`、`mr_versions` (給 `from`、`to` 時)、`read_issue`、`search_code`、`checklist_list` (有 `checklist_id` 時) 一次回傳約 24 KiB，`offset` (選用，0..=1000000) 為起點，結果的 `next_offset` 不是 `null` 時以它再呼叫一次。`offset` 沒有作用的地方 (`mr_versions` 沒有 `from`、`to`，`checklist_list` 沒有 `checklist_id`) 拒絕。合併的 tool 的錯誤訊息以 tool 與選擇參數稱呼 (例：`checklist action tag`)。

下表的 tool 欄為 op。

| tool | 參數 | 結果 | 等 core |
|---|---|---|---|
| `list_tasks` | `kind`：選用，`mr`、`issue`、`repo`、`user` | 可 claim 的與自己 claim 的任務；自己 claim 中的任務有 `ask_human` 的問答時帶 `questions` (任務回合由 daemon 直接 claim，從這裡拿到回答) | |
| | | 前者不含指定給別的 agent 的；未指派的只列給開了任務佇列的 agent | |
| | | `new_triggers`：處理中又被 @ 或再次觸發的次數 | |
| `claim_task` | `id` | 完整任務，含內文 | |
| | `approval_id`：選用 | 只能 claim 等待中的任務 | |
| | | 未指派的只限開了任務佇列的 agent，再依 `claim` 權限：詢問或不受信任時第一次回傳 `pending_approval`，拒絕時錯誤 | |
| `complete_task` | `id` | 只能完成自己 claim 的任務 | |
| | `status`：`done`、`failed` | agent 名稱可偽造，見 [Task List](../../../docs/tasks.md) | |
| | `result`：UTF-8 ≤ 64 KiB | | |
| `checkout` | `id` | GitLab 任務：寫 `CONTEXT.md` | 670 秒 |
| | `path`：選用，1..=512 bytes，只限 MR | MR 另把 repo 放到 `path` 並登記 | |
| | | `path` 預設 `gitlab/<group>/<project>/-/mr-<iid>/repo` | |
| | | 回傳 `path`、`context`、`repo`、`head`、`created` | |
| `clone` | `project`：id 或 `group/project`，1..=255 | clone 預設分支到 `path` 並登記 | 1300 秒 |
| | `id`：選用，綁定的任務 | `path` 預設 `gitlab/<group>/<project>/-/repo` | |
| | `path`：選用，1..=512 bytes | 回傳 `id`、`repo`、`head`、`branch`、`created` | |
| `fetch_discussion` | `id` | 已 checkout 的 GitLab 任務：`DISCUSSION.md` 放 trusted 的背景留言 | 670 秒 |
| | `include_untrusted`：選用 | `include_untrusted` 時另寫 `CONTEXT-untrusted.md` | |
| `comment` | `id` | GitLab 任務：清洗後以 bot 身分發出 | 130 秒 |
| | `body`：1..=64 KiB，不可只有空白 | 回傳 `note_id` | |
| | `new_thread`：選用 | | |
| | `discussion_id`：選用，1..=64 個 hex，回在這個 thread | 不可與 `new_thread`、`file`、`line` 同時 | |
| | `file`、`line`、`side`：選用，行內留言 | | |
| | `side`：`new`、`old` | | |
| | `sha`：選用，40 位小寫 hex，審查時的 MR head，只限行內留言 | MR 之後有新 push 時，行內留言放在該版本的 diff | |
| | | `gitlab.mr.comment_draft` 開啟時 MR 的留言存成 bot 的 draft note，另回 `note` | |
| `propose_reply` | `id`：自己 claim 中的 MR、Issue 任務 | `pending_approval`：使用者審查 (可編輯) 後由 daemon 發出 | |
| | `body`：1..=64 KiB，不可只有空白 | 含秘密、清洗後太長、等待中的回覆超過 3 則時為錯誤 | |
| | | `approval_status`：`used` 已發出、`denied` 拒絕或不能發出、`expired` | |
| `review` | `id`、`action` | `approve`、`unapprove` 第一次回傳 `pending_approval` | 130 秒 |
| | `action`：`approve`、`unapprove`、`request_changes`、`reviewed` | `approve` 權限為允許時直接送出 | |
| | `body`：選用，≤ 64 KiB。留言設為 internal 時 `reviewed` 不送 `body`，也不檢查長度 | `request_changes` 以「要求修改」留言發出，需要 `allow.comment` | |
| | `approval_id`：選用，只對 `approve`、`unapprove` 有作用，`reviewed` 帶了會拒絕 | `allow.approve` 開啟時，`request_changes` 另撤回 bot 的 approve | |
| | | 撤回不需核准，失敗時忽略 | |
| | | `reviewed` 在留言為 internal 時改送固定文字，有 `body` 時回傳 `note` | |
| `issue_update` | `id` | | 130 秒 |
| | `add_labels`、`remove_labels`：合計 ≤ 20 | | |
| | `state`：`close`、`reopen` | | |
| `mr_update` | `id` | 設定 MR 的 reviewer | 130 秒 |
| | `mr`：選用，≥ 1 | `mr` 只能是任務本身的 MR 或這個任務開的 MR | |
| | `project`：選用，1..=255 bytes | 不同專案有相同編號的 MR 時指定 | |
| | `add_reviewers`、`remove_reviewers`：合計 1..=10，GitLab username 格式 | `add_reviewers` 只能是信任名單的人或 bot | |
| `link_repo` | `path`：1..=1024 bytes | 登記 repo，回傳 `id`、`repo` | 130 秒 |
| | core 再檢查去掉 `/workspace/<agent>/` 後 1..=512 bytes | | |
| | `project`：1..=255 | | |
| `fetch_repo` | `repo`：自己登記的 repo | 從 GitLab 更新 mirror，不建立任務 | 1300 秒 |
| `push` | `id`：選用 (省略時用自己 claim 中同專案的任務，或建立 repo 任務)、`branch` | 需要核准時回傳 `pending_approval` | 1300 秒 |
| | `repo`：自己登記的 repo | 改到 CI 設定，`push_ci` 權限為允許時不需要 | |
| | `approval_id`：選用 | 空專案的第一次 push | |
| | | 超過 50 個 commit 或 50 MB | |
| | | force push，`gitlab.force_push = ask` 時 | |
| | | 別人的既有分支 (含別人 MR 的來源分支)，`gitlab.push_foreign = ask` 時 | |
| `create_mr` | `id`、`branch`、`title`、`description` | `iid`、`web_url` | 130 秒 |
| | `target_branch`：選用 | | |
| `resume_after_reset` | `window`：`5h`、`7d`；`note`：選用，最多 500 字元 | `scheduled`、`window`、`resumes_at_ms`、`next` | |
| `usage_report` | `range`：選用，`5h`、`24h` (預設)、`7d`、`quota` (只回 `quota`)；`session`：選用，Claude Code 的 session id (小寫 hex 與 `-`，8..=64) | `untrusted: true`、`sessions` (自己的，token 多的前 10 個)、`cost_usd`、`diagnosis` (`max_context`、`compactions`、`subagents`、`findings`)、`settings` (值與可調範圍)、`tunes_left_today`、`quota` (`five_hour`、`seven_day` 的 `used_pct` 與 `resets_at`，`limited`、`waiting_chats`)、`how_to` | |
| | | `session` 不是自己有用量紀錄的時拒絕；省略時為目前的 session，再來是 token 最多的 | |
| `tune_self` | `setting`：`model`、`subagent_model`、`parallel`、`compact_tokens`、`context_1m`、`read_gate` | `setting`、`before`、`after`、`tunes_left_today` | |
| | `value`：字串 (1..=64 bytes)、非負整數、布林或 null (範圍由 core 檢查)；`reason`：1..=500 字元，不可只有空白 | 不是來自自己的 Environment、範圍外、24 小時超過 10 次時拒絕 | |
| `draft_issue` | `title`：1..=200 字元；`body`：1..=6000 字元；都不可只有空白 | `url`：預填的 `https://github.com/puckwang/uran/issues/new?…` | |
| | | 含秘密、主機路徑、GitLab 主機名稱、設定中的私有名稱，或網址超過 8000 bytes 時拒絕 | |
| `spawn_thread` | `agent`：Agent 名稱；`text`：1..=64 KiB (UTF-8 位元組)，不可只有空白；`title` (選填)：1..=60 字元，不可只有空白；`target` (選填)：3..=275 bytes，只有 ASCII 英數、`.`、`_`、`-`、`/` 與恰好一個 `!` 或 `#`；`model` (選填)：1..=64 bytes 可見 ASCII；`effort` (選填)：`low`、`medium`、`high`、`xhigh`、`max` (格式與範圍由 core 再檢查) | `thread_id`、`task_id`、`agent`、`state` | 有 `target` 時 130 秒 |
| | | 只在 WebUI 對話的回合 (core 以 `X-Uran-Session` 與來源 IP 對到)；沒開 `coordinate`、不是自己也不在 `coordinates` (`["*"]` 為全部)、超過上限時拒絕 | |
| `message_thread` | `thread_id`：小寫 UUID；`text`：同 `spawn_thread` | `thread_id`、`state` | |
| `stop_thread` | `thread_id`：小寫 UUID | `thread_id`、`state` (`stopping` 為還沒結束)、`stopped` | |
| `read_thread` | `thread_id`：小寫 UUID；`view` (選填)：`texts` (預設)、`steps`；`before` (選填，只能配 `steps`)：正整數；`step` (選填，不能配其他兩個)：正整數 | 狀態、`report`，以及 `texts` (最後 20 段文字)、`steps` (最多 50 步與往前翻頁的 `before`) 或 `step` (單一步驟的輸入與結果) | |
| `close_thread` | `thread_id`：小寫 UUID | `{}` | |
| `list_threads` | `tree` (選填)：布林，含下層的下層 | `threads`、`truncated` | |
| `approve_request` | `approval_id`：正整數，或 `request_id`：小寫 UUID (恰好一個)；`approve`：布林 | `approval_id`、`request_id`、`status` (`denied`、`scheduled`)、`runs_in_seconds`、`request` | |
| | | 種類、模型、筆數與等待時間由 core 依設定決定 | |
| `list_peers` | 無 | `peers`：同一棵樹可以互傳的 Thread | |
| `send_peer` | `thread_id`：小寫 UUID；`text`：1..=4000 字元，不可只有空白 | `thread_id`、`state` | |
| `read_peers` | 無 | `messages`：還沒讀過的；`more`：還有沒回傳的 | |
| `scan_packages` | `repo`：1..=1024 bytes | `packages` (數量)、`to_check`、`licenses` 等，見[套件檢查](../../../docs/packages.md) | 670 秒 |
| `share_files` | `to`：Agent 名稱；`files`：1..=20 個路徑，各 1..=1024 bytes；`note` (選填)：≤ 500 字元 | `id`、`to`、`path`、`files`、`expires_at` | 130 秒 |
| | | `to` 不在 `handoff_to`、路徑或內容不合規定、處理過不受信任的任務、不是來自自己的 Environment 時拒絕 | |
| `list_handoffs` | 無 | `handoffs`：`id`、`from`、`note`、`path`、`files`、`created_at`、`expires_at` | |
| `report` | `status`：`review_ready`、`blocked`、`note`；`summary`：1..=4000 字元 | `{}` | |
| `set_title` | `title`：1..=60 字元、一行，不含控制、bidi、零寬字元 | `title`、`applied` | |
| | | 只有 Thread 的回合能用 | |
| `show_browser` | 無 | `shown` | |
| `show_artifact` | `path` (1..=1024 bytes，不含控制、bidi、零寬字元) 或 `images` (1..=12 個 `{path, label}`) 恰好一個；選填 `title`：1..=60 字元、一行；`options`：2..=6 個不重複、各 1..=80 字元；`recommended`：`options` 之一 | `artifact`、`version`、`title`、`name`、`kind`、`link`、`missing`、`withheld`、`note` | 130 秒 |
| | | 只有 WebUI 對話的回合能用 | |
| `show_site` | `port`：1..=65535；`path` (選填)：`/` 開頭，≤ 1000 個可見 ASCII 字元，不含 `\` | `site`、`note` | |
| | | 只有 WebUI 對話的回合能用 | |
| `notify_user` | `message`：1..=200 字元、一行，不含控制、bidi、零寬字元 | `notified` | |
| `schedule` | `action`：`wake` (`minutes`：1..=10080、`text`)、`recurring` (`title`、`text`、`cron`、`same_chat`)、`watch` (`text`，以及 `reviewer` 或 `mrs` (1..=20 個 `group/project!iid`) 恰好一個)、`list`、`cancel` (`id`)；只收該動作的欄位 | `wake`：`id`、`at`；`recurring`：`id`、`state`；`watch`：`id`、`on`、`state`；`list`：`schedules`；`cancel`：`id`、`canceled` | |
| | `text`：1..=8 KiB；`cron`：1..=120 個 ASCII 字元，內容由 core 檢查 | 只有 WebUI 對話的回合能用 | |
| `confirm_later` | `action`：`add` (`question`、`chose`、`undo`)、`list`、`withdraw` (`id`、`reason`)；只收該動作的欄位 | `add`：`id`、`open`，或使用者已給的 `answer`、`agreed` (修改還沒送到這段對話時另有 `change`：改回來的方式與規則)；`list`：`items`、`untrusted_threads`、`truncated`；`withdraw`：`id`、`withdrawn` | |
| | 文字各 1..=500 字元，不可只有空白 | 只有 WebUI 對話的回合能用 | |
| `checklist_gen` | `repo`：agent 資料夾內的 repo，規則同 `checkout` 的 `path` | `checklist_id`、`items`、`files`、`truncated` | 90 秒 |
| | `base`：1..=255，英數與 `._/~^-`，不以 `-` 開頭、不含 `..` (miranda 只擋開頭的 `-`，其餘由 core 檢查) | 一個 hunk 一項，含未 commit 的修改，不含未追蹤的檔案 | |
| | `name`：選用，1..=100 字元 | 超過 2000 項只留前 2000 項，`truncated: true` | |
| | | 不是從 agent 所屬 Environment 的容器呼叫 (來源 IP 不符) 時拒絕 | |
| | | 每個 agent 保留最新 50 份，30 天後刪除 | |
| `checklist_tag` | `checklist_id`、`tag`：1..=32，小寫英數開頭，之後為小寫英數與 `-`、`:` | `changed`：變更的項目數 | |
| | `items`：選用，1..=500 個項目 id，省略為全部 | 不在這份 checklist 的項目、每項超過 16 個 tag 時拒絕 | |
| | `remove`：選用，移除 tag | | |
| `checklist_list` | 都選用：`checklist_id`；有 `checklist_id` 時可加 `tag`、`missing`、`offset` | 無 `checklist_id`：自己的 checklist 與各 tag 的項目數 | |
| | | 有 `checklist_id` 時分頁：`total`、`items`、`next_offset` | |
| | | 有 `checklist_id`：項目的 `item_id`、`file`、`start`、`end` (新版的行號)、`tags`，依檔案與行號排序 | |
| | | 其他 agent 的 checklist 回報不存在 | |
| `request_related_mrs` | `id` | 每個 MR 都能直接接手時直接處理 | 1300 秒 |
| | `mrs`：1..=20 個 `{project, iid}` | 否則第一次回傳 `pending_approval` | |
| | `reason`：1..=1000 字元 | 每個 MR 的 `status` 與 `task_id` | |
| | `approval_id`：選用 | `status`：`claimed`、`held_by`、`held`、`failed` | |
| | | `held_by` 另有 `agent`、`sessions` | |
| `read_mr` | `project`：id 或 `group/project`，1..=255；選用 `section` (`overview`、`discussions`、`diff`)、`path` (1..=1024)、`offset` (≤ 1000000)、`line` (≤ 100000000) | `{untrusted: true, note, merge_request}`：一頁約 24 KiB，`next` 為下一頁的參數 | 670 秒 |
| | `iid` | 範圍外的 MR 依設定回傳 `pending_approval` 或錯誤 | |
| | `approval_id`：選用 | | |
| `read_threads` | `id`；`offset`：選用 | `{untrusted: true, note, threads}`：`total`、`threads`、`next_offset` | 670 秒 |
| | `note_offset`：選用，0..=1000000 | 只讀 `offset` 那個 thread 從第 `note_offset` 則起的留言 (前一頁的 `next_note_offset`) | |
| | | 每個 thread：`index`、`discussion_id`、`by_bot`、`resolvable`、`resolved`、`file`、`line`、`replies`、`notes` | |
| `resolve_thread` | `id`：MR 任務 | `{discussion_id, resolved}` | 130 秒 |
| | `discussion_id`：1..=64 個 hex 字元 | 只能處理 bot 開的 thread | |
| | `resolved`：選用，預設 `true`，`false` 為重新開啟 | | |
| `mr_versions` | `id`：MR 任務 | `{untrusted: true, note, versions}` | 670 秒 |
| | `from`、`to`：選用，版本 id，兩個都給或都不給 | 都不給：版本清單；都給：兩次 push 之間的 `diffs` (每個檔案截到 16 KiB)、`file_count`、`next_offset` | |
| | `offset`：選用，差異的檔案起點 | | |
| `read_issue` | `project`：id 或 `group/project`，1..=255 | `{untrusted: true, note, issue}`：標題、label、描述 (只在第一頁)、公開留言、`note_count`、`next_offset` | 670 秒 |
| | `iid`；`offset`：選用，留言起點 | 只限範圍內；機密 Issue 拒絕，internal note 不回傳 | |
| `read_images` | `kind`：`mr`、`issue`；`project`、`iid`；`images`：1 到 10 個 12 位 hex 編號 | `{untrusted: true, note, images}`：`project_id`、`path` 與每張的 `file` (容器內路徑) 或 `error` | 670 秒 |
| `read_reports` | `id`：MR 任務，或 `project` 與 `iid`：範圍內任一 MR；`offset`：選用；`pipeline`、`job`、`line`：選用，>= 1；`jobs`：選用，布林 | `{untrusted: true, note, reports}`：pipeline 的狀態、coverage、失敗的 job 與 log、各 suite 的數字 (只在第一頁)、`failure_count`、失敗的測試、`next_offset` | 670 秒 |
| | `job` 不與 `offset`、`jobs`、`pipeline` 併用；`line` 要有 `job` | 沒有 pipeline 時 `pipeline: null`；`jobs` 時為 job 清單；帶 `job` 時只有 `job`、`log`、`from_line`、`next_line`、`truncated` | |
| `run_pipeline` | `project`、`iid`；`action`：`retry`、`new` | 重跑最新 pipeline 失敗的 job，或觸發新的：`{pipeline, status}`；權限為詢問時回傳 `pending_approval` | 130 秒 |
| `search_code` | `project`：id 或 `group/project`，1..=255 | `{untrusted: true, note, search}`：最多 50 筆 `path`、`line`、`data`，分頁 (`next_offset`) | 670 秒 |
| | `query`：2..=200 字元，不可有控制字元；`offset`：選用 | 只限範圍內，搜尋預設分支 | |
| `list_projects` | `search`：選用，1..=100 字元，不可有控制字元；`page`：選用，1..=50 | `{untrusted: true, note, list}`：`items`、`page`、`next_page`；只有範圍內的專案 | 670 秒 |
| `list_mrs`、`list_issues` | `project`：id 或 `group/project`，1..=255 | 同上；`list_issues` 不含機密 Issue | 670 秒 |
| | `state`、`author`、`reviewer` (只限 MR)、`assignee` (只限 Issue)：選用，1..=255 | 需要對應的 `allow.review_mr` 或 `allow.process_issue` | |
| | `labels`：選用，1..=10 個；`search`、`page` 同上 | | |
| | `group` (只限 MR)：選用，1..=255，不可與 `project` 同時使用；`list_mrs` 的 `project` 可省略，但 `project`、`group`、`reviewer`、`author` 至少一個 | 跨專案時每筆另有 `path`、`sha`，並有 `filtered_out`、`truncated` | |
| `list_branches` | `project`；`search`、`page` 同上 | 同上；每筆含 `protected` (讀不到時視為 `true`) | 670 秒 |
| `list_pipelines` | `project`；`ref`、`status`：選用，1..=255；`page` 同上 | 同上 | 670 秒 |
| `list_labels` | `project`；`search`、`page` 同上 | 同上；每筆 `name`、`description` | 670 秒 |
| `comment_on` | `project`：id 或 `group/project`；`kind`：`mr`、`issue`；`iid` | 對範圍內任一 MR、Issue 留言 (不需 claim)，清洗同 `comment` | 130 秒 |
| | `body`：1..=64 KiB | `gitlab.comment_any`：`deny` 時為錯誤、`ask` 時回傳 `pending_approval` (使用者核准前看得到整則)、`allow` 直接發出 | |
| | `discussion_id`：選用，同 `comment` | | |
| | `approval_id`：選用 | 核准綁定 agent、專案、iid、位置或 thread 與清洗後的內容 | |
| `label_on` | `project`、`kind`、`iid`：同 `comment_on` | 加或移除範圍內任一 MR、Issue 的 label (不需 claim) | 130 秒 |
| | `add_labels`、`remove_labels`：合計 1..=20 | `gitlab.label_any`：`deny` 時為錯誤、`ask` 時回傳 `pending_approval`、`allow` 直接送出 | |
| | `approval_id`：選用 | 核准綁定 agent、專案、類型、iid 與 label | |
| `merge_mr` | `project`：id 或 `group/project`；`iid` | 合併範圍內的 MR (不需 claim)：`{merged, sha, target_branch}`；GitLab 不能合併時為錯誤 | 130 秒 |
| | `sha`：agent 看過的 HEAD，40 字元小寫 hex | 與 MR 目前的不同時為錯誤 | |
| | `squash`：選用，省略時照 MR 的設定 | `gitlab.approval.merge`：`ask` 時回傳 `pending_approval`、`auto` 直接合併；`gitlab.allow.merge` 關閉時為錯誤 | |
| | `approval_id`：選用 | 核准綁定 agent、專案、iid、HEAD、目標分支與 squash | |
| `ask_human` | `id`：自己 claim 中的任務 | `{question_id, task, status: waiting_for_answer}`：任務回到佇列並暫停 | |
| | `question`：1..=4000 字元 | 使用者回答後重新排隊給同一個 agent，`claim_task` 的 `questions` 帶回答 | |
| `request_human_takeover` | `id`：自己 claim 中的任務 | 任務標為 `failed`，結果為 `needs a human: <reason>`| |
| | `reason`：1..=1000 字元 | | |
| `list_agents` | 無 | `[{name, environment, claimed_tasks, sessions: [{session, kind, task}]}]`；WebUI 對話 (`kind` 為 `chat`) 沒有 `session` | |
| `transfer_task` | `id` | `{id, claimed_by}` | 130 秒 |
| | `to`：agent 名稱 | 對方沒有執行中的 session 且規則不符時，回傳 `pending_approval` | |
| `uran_info` | 無 | `uran`、`restart_needed`、`services`、`agent`、`environment`、`gitlab`、`settings`、`note` | 130 秒 |
| `propose_lesson` | `lesson`、`reason`：各 1..=500 字元 | `approval`、`note` (不等核准)；不能提出的情況由 core 拒絕，見 [MCP tool](../../../docs/mcp-tools.md#提出檢討) | |
| `tidy_lessons` | `action`：`read`，或 `propose` 加上 `rev` (64 個十六進位字元)、`claude_md` (最多 64 KB)、`lessons` (檢討的編號)、`note` (1..=500 字元) | `read` 回 `claude_md`、`rev` 與檢討；`propose` 回 `approval`、`note` (不等核准)，見 [MCP tool](../../../docs/mcp-tools.md#提出檢討) | 130 秒 |
| `propose_setting` | `key`：1..=64 字元 | `status: unchanged`、`allowed`：已是這個值、網域已允許 | |
| | `value`：必填，null、布林、非負整數、字串或字串清單 (JSON 2000 bytes 以內) | 或 `pending_approval` | |
| | `reason`：1..=500 字元，不可只有空白 | 不能提出的鍵與值由 core 拒絕，見 [MCP tool](../../../docs/mcp-tools.md#查詢與提出設定) | |
| `request_forward` | `port`：1024..=65535 | `status: forwarded`：這個 Environment 已轉送 | |
| | `reason`：1..=1000 字元 | 或 `pending_approval` | |
| | | 別的 Environment 已轉送時為錯誤 | |
| | | `port` 是 `web.port` 時為錯誤 | |
| `request_approval` | `question`：1..=1000 字元 | `pending_approval` | |
| | `task_id`：選用 | 等待中的 `ask` 超過 3 個、任務不是自己 claim 中的時為錯誤 | |
| `request_package` | `ecosystem`：`npm`、`nuget`、`pypi` | `status: allowed`：已在白名單 | |
| | `name`：1..=214 bytes | 或 `pending_approval` | |
| | `reason`：1..=1000 字元 | Environment 關閉申請時為錯誤 | |
| `request_component` | `component`：`node`、`python`、`rust`、`dotnet`、`playwright` | `status: installed`：這個 Environment 已有；`installing`、`failed`：在設定裡但還沒裝好 | |
| | `version`：一到三段數字，以 `.` 分隔 | 或 `pending_approval` | |
| | `reason`：1..=1000 字元 | Environment 關閉申請時為錯誤 | |
| `approval_status` | `approval_id` | `status`：`pending`、`approved`、`denied`、`expired`、`used`；核准後 uran 還在套用時為 `pending` 並附 `note` | |
| `wait_approval` | `approval_id` | 同 `approval_status`，`pending` 時等到有結果，最多 600 秒 | 最多 10 分鐘 |
| | | 不是自己的核准時為錯誤 | |
| `permission_prompt` | `tool_name`：1..=200 bytes | 只給 claude 的 `--permission-prompt-tool` 用 (WebUI 對話的回合)，見下方 | 最多 11 分鐘 |
| | `input`：object | 回覆的文字：`{"behavior":"allow","updatedInput":<原輸入>}` 或 `{"behavior":"deny","message":…}` | |
| | `tool_use_id`：選用，≤ 200 bytes | 任何錯誤 (參數、沒有 session、core 拒絕、沒連線或逾時；等答案時斷線或逾時先再查，連續 60 秒才算) 都回 deny，不回 `isError` | |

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

## 等核准

miranda 查詢時把 claude 附在 `_meta` 的 `claudecode/toolUseId` 以 `tool_use_id` 一併送給 core (1–200 個英數字、`_`、`-`；格式不同時不送)，core 依它判斷是否回 `more`。agent 呼叫的 `approval_status`、`wait_approval` 不接受這個欄位。

core 回傳 `pending_approval` 時，miranda 先不回給 agent，每秒以 `approval_status` 查一次，最多 600 秒。一次 tool 呼叫的總時間 (第一次呼叫、等待、重試) 不超過 1290 秒 (Claude Code 的 `MCP_TOOL_TIMEOUT` 1300 秒減 10 秒)：等待只到剩下的時間。

| 結果 | 回給 agent |
|---|---|
| `approved`，tool 有 `approval_id` 參數 (`claim_task`、`review`、`push`、`read_mr`、`comment_on`、`label_on`、`run_pipeline`、`request_related_mrs`、`clone`、`comment`、`issue_update`、`mr_update`、`create_mr`、`merge_mr`、`resolve_thread`)，且該 tool 的上限放得進剩下的時間 | 帶 `approval_id` 以同樣的參數再呼叫一次 core，回傳那次的結果；再得到 `pending_approval` 時不再等，直接回傳 |
| `approved`，上限放不進剩下的時間 (`push`、`clone`、`request_related_mrs` 一律如此) | `{"approval_id", "approval_status": "approved", "note"}`：提示只帶 `approval_id` 再呼叫一次 |
| `approved`、`used`，其他 tool | `{"approval_id", "approval_status"}` |
| `denied`、`expired` | `isError: true`，訊息含核准編號與狀態 |
| `pending` 且 core 附 `more: true` (同一則訊息還有同一個 tool 的呼叫排在後面) | 不等，回傳 `pending_approval` 與提示：後面的呼叫都送出後再 `wait_approval` |
| 600 秒 (或剩下的時間) 仍是 `pending` | 照舊回傳 `pending_approval`，另附提示：可以 `wait_approval` |
| core 斷線、沒有回覆 | 時間內繼續查，恢復後照上面處理；一直沒有恢復時回傳 `pending_approval`，另附提示：可以 `wait_approval` |
| agent 斷線 | 停止等待，不重試 |

- 重試的「等 core」照該 tool 的上限，從重試時起算。
- agent 只帶 `approval_id` 呼叫上表的 tool (參數只有這一個，正整數) 時，miranda 先以 `approval_args` `{approval_id, op}` 向 core 取回建立核准時的參數 (只限同一個 agent 與 tool)，再照一般呼叫檢查參數與送出；core 拒絕 (沒有記下參數、已用掉、拒絕) 時回 JSON-RPC 錯誤。
- 同時等待的呼叫每個 agent 最多 8 個，超過時直接回 `pending_approval`。
- 不保存請求：miranda 重啟時等待中的呼叫中斷，agent 以 `approval_status` 或 `wait_approval` 接續。

## hook (agent → miranda)

`POST /hook`：Claude Code 的 hook `/opt/uran/hooks/report` 回報的用量 ([uran Task List](../../../docs/tasks.md#用量回報-hook))。入口檢查同 `/mcp`：Origin、Content-Type、`X-Uran-Agent`、`X-Uran-Session`、body 上限。

| 欄位 | 規則 |
|---|---|
| `kind` | `tool`：PostToolUse；`tool_failure`：PostToolUseFailure；`redefine`：Bash 執行前，定義 alias、`hash -p`、`git -c include.path`，只用於通知、不算用量，要有 `target`；`notify`：Bash 執行前，指令拆開後符合權限模式 notify 的規則，同上，另要有 `rule` |
| | 以上都要有 `tool`、不可有 `model` |
| | `turn`：Stop、SubagentStop，不可有 `tool`、`skill` |
| | `skill`：UserPromptExpansion (使用者輸入 `/名稱`)，要有 `skill`，不可有 `tool`、`model`、`target` |
| `tool`、`skill`、`model` | 選用，1..=128 個 `[A-Za-z0-9_.:@/-]` |
| `input_tokens`、`output_tokens`、`cache_read_tokens`、`cache_creation_tokens`、`cache_creation_1h_tokens` | 選用，0..=10^9 的整數；`cache_creation_1h_tokens` (1 小時 TTL 的 cache write) 不可大於 `cache_creation_tokens` |
| `claude_session` | 選用，Claude Code 的 session id (hook 輸入的 `session_id`)：8..=64 個小寫 hex 與 `-` |
| `target` | 選用，只限 `tool`、`redefine` 與 `notify`：Bash 的指令 (`redefine` 為換成規則寫法的那個定義，`notify` 為拆開後的那個指令) 或檔案路徑，1..=1024 位元組、不含控制字元 (hook 送前 256 字元，控制字元換成空白)；core 比對[權限模式](../../../docs/configuration.md#權限模式) notify 的規則 (`tool` 的 Bash 不比對，由 `notify` 回報)，符合時通知存遮蔽秘密後的前 300 字元，其他不儲存 |
| `rule` | 只限 `notify`，必填：比對到的規則，1..=128 位元組、不含控制字元；core 只認內嵌且目前模式為 notify 的規則 |
| 其他欄位、重複的 key、型別不符 | 400 |

| 結果 | 回應 |
|---|---|
| 格式不符 | 400 |
| core 收下，含超過每分鐘上限而丟棄的 | 204 |
| core 沒有連線或拒絕 | 503 |

`POST /hook/quota`：statusLine `/opt/uran/hooks/statusline` 回報的訂閱配額 ([uran Task List](../../../docs/tasks.md#訂閱配額))。入口檢查同 `/mcp`。

| 欄位 | 規則 |
|---|---|
| `five_hour`、`seven_day` | 選用，至少一個：`{used_percentage, resets_at}` |
| `used_percentage` | 0..=100 的數字 |
| `resets_at` | epoch 秒，2020..2100 年 |
| 其他欄位、型別不符 | 400 |

成功 204；core 沒有連線或拒絕 503。

`POST /hook/mask`：`/opt/uran/hooks/mask-secrets.py` 請 core 找出 tool 結果中暫停的 secret ([秘密的比對](../../../docs/security.md#秘密的比對))。入口檢查同 `/mcp`。

| 欄位 | 規則 |
|---|---|
| `texts` | 1..=1000 個字串 |
| 其他欄位、型別不符 | 400 |

成功 200：`{"spans": [[[頭, 尾, 名稱], …], …]}`，與 `texts` 一一對應，位置以 Unicode 字元計。core 沒有連線、拒絕或 2 秒沒有回應 503。

`POST /hook/scan`：`/opt/uran/hooks/scan-tools.py` 在工具執行前請 core 檢查要送出的內容 ([呼叫工具前的掃描](../../../docs/security.md#呼叫工具前的掃描))。入口檢查同 `/mcp`。

| 欄位 | 規則 |
|---|---|
| `tool` | 工具名稱，1..=128 個可見的 ASCII 字元 |
| `tool_use_id` | 這次呼叫的 id，200 bytes 以內，可以是空的。`ask` 時 core 以它對到權限詢問：寫出原因，而且只由使用者回答 |
| `why` | hook 自己決定要詢問的原因 (例如內容太長)；有它時 `parts` 是空的，回答一律是 `ask` |
| `parts` | 沒有 `why` 時 1..=200 段 `{tool, name, text, line, column, derived}`，`text` 合計 512 KiB 以內；六個欄位都必填 |
| 其他欄位、型別不符 | 400 |

- `tool` 是檢查的類別 (`commands` 等)；`name` 是位置的名稱，200 bytes 以內；`line`、`column` 是這一段的起點，從 1 算
- `derived`：由前面的內容推出來的 (例如去掉引號的指令)，只回報前面沒命中的規則

成功 200：`{"action": "block"|"ask"|"notify"|null, "message": …}`。core 沒有連線、拒絕、3 秒沒有回應或回答沒有 `action` 時 503，hook 重試後擋下。

`POST /hook/results`：`/opt/uran/hooks/mask-secrets.py` 在結果交給模型前，請 core 找出疑似給 Agent 的指示 ([工具結果的掃描](../../../docs/security.md#工具結果的掃描))。入口檢查同 `/mcp`。

| 欄位 | 規則 |
|---|---|
| `tool` | 工具名稱，1..=128 個可見的 ASCII 字元；載入的 `CLAUDE.md` 為 `InstructionsLoaded` |
| `at` | 讀的檔案、專案或網址，4096 bytes 以內，沒有時為空 |
| `call` | 這次工具呼叫的 id，1..=64 bytes。重送時相同，得到同樣的說明 |
| `replaceable` | 結果可以換掉。`false` 時會擋下的規則改為 `ask` |
| `parts` | 1..=200 段 `{name, text, line, column}`，`text` 合計 512 KiB 以內；四個欄位都必填 |
| 其他欄位、型別不符 | 400 |

成功 200：`{"action": "block"|"ask"|"notify"|null, "message": …, "spans": [[[頭, 尾], …], …]}`。`message` 是給 Agent 的說明；`spans` 是每一段要移除的位置，以字元計。core 沒有連線、拒絕、3 秒沒有回應或回答缺少欄位時 503，由 hook 決定。

## 控制通道 (miranda ↔ core)

一行一個 JSON，每行上限 1 MiB。超過、非 UTF-8 或格式錯誤時中斷連線。core 在「等 core」的上限內沒有回覆時，tool 結果為錯誤 `isError: true`，訊息請 agent 以同樣的參數重試 (core 仍會完成請求；留言與開 MR 重試時拿到上次的結果，push 回報已是最新，不會再送一次)。

```
miranda → core  {"id":1,"op":"claim_task","agent":"main","session":"0123456789abcdef","source":"10.231.0.10","args":{"id":3}}
core → miranda  {"id":1,"ok":true,"result":{…}}
                {"id":1,"ok":false,"error":"task 3 is not queued"}
```

`tools/list` 對 core 是 op `agent_modes` (args 為 `{}`，不帶 `source`)，回 `{"modes": [...], "peers": bool, "handoff": bool, "notify": bool}`：`X-Uran-Agent` 那個 Agent 的工作模式 (設定外的名稱為空)，這個 session 是不是可以互傳訊息的 Thread，這個 Agent 能不能交接檔案，與使用者有沒有讓它發瀏覽器通知。不是 tool，agent 直接呼叫時拒絕。

`permission_prompt` 對 core 是兩個 op：先 `permit_ask` (args 為 tool 的參數)，回 `{"request_id": …}`；之後每秒 `permit_poll` (args 為 `{"request_id": …}`)，回 `{"pending": true}` 或答案。core 只對執行中的 WebUI 對話回合 (`session`)、來自它的 Environment 的 IP (`source`) 建立詢問，一段對話同時最多 16 個；args 的 `tool_use_id` 與輸入和使用者先允許的呼叫相同時，直接允許；10 分鐘沒有回答時答案為 deny。miranda 只轉送 `behavior` 與 `updatedInput` (allow 時必須是 object) 或 `message`。

`session` 是 `X-Uran-Session` 的值。`source` 是 MCP 連線的來源 IP (由連線取得，header 與參數都不能指定)，只有 tool 呼叫、`/hook/inbox`、`/hook/mask`、`/hook/scan` 與 `/hook/results` 帶；core 以它確認 `checklist_gen`、`permit_ask`、`tune_self`、`notify_user` 來自 agent 所屬 Environment 的容器 (固定 IP)，不符或沒有時拒絕。`POST /hook` 以 op `hook_event` 轉送，args 是上表的欄位；`POST /hook/quota` 以 op `quota_report` 轉送，args 是上表的欄位；`POST /hook/mask` 以 op `mask_paused` 轉送，帶 `source`，core 只比對那個 IP 所屬 Environment 的；`POST /hook/scan` 以 op `tool_scan`、`POST /hook/results` 以 op `scan_results` 轉送，帶 `source`，core 拒絕來自其他 Environment 的 Agent。

## 結果格式

- `tools/call` 的結果文字是 JSON 物件或陣列時，改成精簡文字 (`src/compact.rs`)：去掉 `null`、空字串、空陣列與空物件，物件一行一個 `key: value`，同欄位的清單為表格行
- header `X-Uran-Format: json` (不分大小寫) 時不轉換 (`git-remote-uran`、e2e、測試)；permission prompt tool 的結果一律不轉換

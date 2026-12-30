# 控制通道 (oberon ↔ core)

core 以 `exec -i uran-oberon /oberon control` 連到容器內的 unix socket `/tmp/oberon/control.sock`，0600。

`github-fetch` 不使用控制通道：參數是唯一的命令列引數，結果是 stdout 的一行 JSON 與 exit code，見 [github-fetch](architecture.md#github-fetch)。

- **連線**：一次只有一條
    - 已有連線時，新的連線直接關閉
- **格式**：一行一個 JSON，每行上限 1 MiB
    - 超過、非 UTF-8 或格式錯誤就中斷連線
    - oberon 的結果超過上限時改回錯誤 `the result is too large`，不中斷
- **開始**：core 先送 `init`
    - 連線中斷時，oberon 丟棄設定與 token，等下一次 `init`
- **每個 op**：以 GitLab API 重新確認專案在範圍內：id、路徑或群組，且不在排除的專案與群組
    - repo 網址在設定的 GitLab 之下
    - 再檢查一次對應的 `allow` 開關
    - `read_mr` 的範圍外讀取例外，見下列

<!-- -->

- **core → oberon 請求**：`{"id":N,"op":"…","args":{…}}`
- **oberon → core 回覆**：`{"id":N,"ok":true,"result":…}` 或 `{"id":N,"ok":false,"error":"…"}`
    - `comment`、`set_labels`、`run_pipeline` 的錯誤確定沒有改動 GitLab 時加上 `"retry":true` (core 稍後重試)：未初始化，或 GitLab 的錯誤以 `not sent: ` 開頭
    - `mr_info`、`issue_info` 失敗時，core 以錯誤為 `not initialized` 或以 `not sent: ` 開頭判斷是暫時的，稍後再讀
    - 寫入的 op (`comment`、`review`、`resolve_thread`、`drafts`、`draft_publish`、`draft_delete`、`issue_update`、`set_labels`、`set_labels_check`、`mr_update`、`create_mr`、`pipeline_check`、`run_pipeline`、`merge_check`、`merge`、`web_update`、帶 `reply` 的 `set_state`) 中所有 API 呼叫共用一個 45 秒的總期限
    - 不帶 `reply` 的 `set_state` 為 20 秒 (core 只等 30 秒)
- **oberon → core 事件**：`{"event":"new_task","seq":S,"task":{…}}`
    - `{"event":"poll","report":{…}}`
    - `{"event":"api","calls":[…],"dropped":N}`
    - `poll`、`api` 不需確認
- **core → oberon 確認**：`{"ack":S,"ok":true|false,"state":…,"reply":…}`
    - `existing: true`：core 之前就有這個任務 (oberon 重建後重送)，不計入 label 觸發每小時的額度
    - `state` 為任務的狀態 label，省略為 `queued`
    - `reply` 為 core 的固定通知，選用
    - 該 thread (或 MR、Issue) 最新的留言已是 bot 在 10 分鐘內發的同樣內容時不再發出 (上次的確認逾時後重送)

## 請求

- `init` (`url`、`token`、`trigger_users` (選用，省略時沒有人能觸發)、`trusted_users`、`bot_username`、`branch_prefix`、`extra_branch_prefixes` (選用，最多 10 個))
    - `scope`：`project_ids`、`project_paths`、`groups`，不可全空
        - 專案合計最多 100，群組最多 100
        - 選用 `exclude_project_ids`、`exclude_project_paths`、`exclude_groups`，優先於範圍
        - 排除的專案合計最多 100，群組最多 100
    - `allow`：`review_mr`、`process_issue`、`comment`、`issue_update`、`clone`、`push`、`create_mr`、`approve`，缺一就拒絕
        - `mr_update`、`pipeline`、`merge` 選用，預設 `false`
        - `create_mr` 需要 `push`
    - `mr`、`issue`：`label`、`allow_untrusted_creators`、`trigger_users`、`trusted_users`、`triggers` (省略時全部開啟)
        - `trigger_users`、`trusted_users` 選用，設定時取代全域的名單 (空清單為這一類沒有人)
    - 名單各最多 100 個 username，可以是空的
    - `keep_repo_claude`：`claude_md`、`claude_rules`、`claude_dir`、`mcp`
    - `poll_secs`：60..3600
    - `poll`：選用，輪詢 To-Do 與觸發 label；省略為 `false` (不輪詢，GitLab 的請求照常)
    - `since`、`internal_notes`、`state_labels`
    - `force_push_branches`：選用，可以 force push 的分支 pattern
        - `*` 萬用字元，最多 100
        - 空或省略為一律不可
    - `result`：`{}`
        - 先以 `GET /user` 確認 token 的擁有者等於 `bot_username`，大小寫不分
        - 不同或讀不到時拒絕
        - 驗證失敗時，core 中斷連線並重試
- `set_poll` (`enabled`：布林)：開關 To-Do 與觸發 label 的輪詢；core 在有沒有 Agent 開任務佇列改變時送
    - 不是 object、型別不符、未知欄位時拒絕，開關不變
    - 連線中斷時回到不輪詢；`result`：`{enabled}`
- `checkout` (`agent`、`project_id`、`iid`)
    - `kind`：`mr`、`issue`
    - `note_id`：選用，觸發的留言
    - `repo`：agent 資料夾內的相對路徑
        - MR 必填，Issue 不可
        - core 的預設為 `gitlab/<group>/<project>/-/mr-<iid>/repo`
    - `static_scan`：選用，MR 掃描新增與修改的行 (`gitlab.static_scan`)
    - `lockfiles`：選用，取出 MR 改到的 lockfile (`sca.enabled`)
    - `result`：`path`、`context`：agent 容器內的路徑
        - MR 另有容器內路徑 `repo`、`head`、`created`
        - `created: false`：已存在的同一個專案的 repo，工作目錄不動，只補仍是空目錄的 submodule
        - `submodules` (`rel`、`repo`、`project_id`、`project`、`head`)：已取得的 submodule；`skipped_submodules` (`path`、`reason`)：略過的；沒有時省略
        - `static_scan`：有要求時的掃描結果，見 [`static_scan` 的結果](#static_scan-的結果)
        - `lockfiles`：有要求而且有改到時，見 [`lockfiles` 的結果](#lockfiles-的結果)
- `fetch_discussion` (同 `checkout`，不帶 `repo`)：必須已 checkout
    - `include_untrusted`
    - `result`：`discussion`：`DISCUSSION.md`
        - `untrusted`：`CONTEXT-untrusted.md`，`include_untrusted` 時
- `mirror_remove` (`project_id`)：刪除這個專案的 mirror (持有它的鎖)；有沒有 repo 使用由 core 檢查
    - `result`：`removed`：`false` 為本來就沒有
    - 不是 oberon 建立的、10 分鐘內 fetch 過的拒絕
- `resolve_project` (`project`)：id 或 `group/project`
    - `purpose`：選用，`link` 或 `read_mr`
        - `read_mr`：範圍外但 bot 看得到、未排除的專案也可以 (core 依 `gitlab.read_mr_out_of_scope` 決定是否核准)，回傳正規的 id 與路徑；需要 `allow.review_mr`
    - `result`：`project_id`、`path`
        - 必須在範圍內，repo 網址在設定的 GitLab 之下
        - 需要 `allow.clone`，`purpose` 為 `link` 時需要 `allow.push`
- `clone` (`agent`、`project_id`)
    - `repo`：同 `checkout`
        - core 的預設為 `gitlab/<group>/<project>/-/repo`
    - `result`：`project_id`、`project`、`branch`、`repo`、`head`、`created`，有 submodule 時另有 `submodules`、`skipped_submodules`
        - 預設分支交付到 `repo`，處理同 `checkout` 的 MR，沒有 `CONTEXT.md`；`repo` 也可以是空目錄
- `mr_info` (`project`)：id 或 `group/project`
    - `iid`
    - `result`：`project_id`、`path`、`iid`、`state`
        - `author`：建立者，不合法的 username 為空字串
        - `title`：清除控制字元，≤ 150 字元
        - `web_url`：在設定的 GitLab 之下，否則空字串
        - `sha`：HEAD，不合法時 `null`
        - `changes`：變更的檔案數，GitLab 的 `changes_count`
        - `changes` 同輪詢事件：字串，如 `"1000+"`
        - `changes` 清除控制字元、≤ 16 字元，尚未計算時 `null`
        - core 依 `gitlab.mr.max_changed_files`、`large_mr` 判斷
        - 範圍與 repo 網址檢查同 `resolve_project`
        - 需要 `allow.review_mr`
- `mr_new_notes` (`project_id`、`iid`、`count`)：MR 最新的 `count` 則非系統留言中，不是 bot 寫的有幾則；core 盯 MR 時用
    - `result`：`others`，只有數量，不含內容與作者；只看最新 100 則 (含系統留言)
    - 範圍檢查同 `resolve_project`；需要 `allow.review_mr`
- `issue_info` (`project`、`iid`)：同 `mr_info`
    - `result`：`project_id`、`path`、`iid`、`state`、`author`、`title`、`web_url`
        - 機密 Issue 拒絕；範圍檢查同 `resolve_project`；需要 `allow.process_issue`
- `list_projects` (`search`、`page`)：`search` 1..=100 字元，不可有控制字元；`page` 1..=50，每頁 50 筆
    - `result`：`items` (`project_id`、`path`、`web_url`、…)、`page`、`next_page`
        - 未封存且在範圍內的專案：範圍只有一個群組 (沒有 `projects`) 時列該群組含子群組中 bot 看得到的專案 (`GET /groups/:id/projects`)，否則列 bot 是成員的專案
- `list_mrs`、`list_issues` (`project`、`search`、`state`、`labels`、`author`、`page`)：`list_mrs` 另可 `reviewer`，`list_issues` 另可 `assignee`
    - 其他類型的篩選欄位一律拒絕；值都經 URL encode
    - `result`：`project_id`、`path`、`items`、`page`、`next_page`
        - `list_issues` 以 `confidential=false` 查詢，回傳中仍為機密的項目丟棄
        - 需要 `allow.review_mr`、`allow.process_issue`
    - `list_mrs` 沒有 `project` 時跨專案，`group`、`reviewer`、`author` 至少一個；`group` 不可與 `project` 同時使用
        - `group`：群組路徑 (不收數字 id)；被排除或與範圍沒有交集時拒絕，不查詢 GitLab。以 id 設定的專案先查路徑再判斷
        - 有 `group`：`GET /groups/:id/merge_requests` (含子群組)；沒有：範圍只有一個專案或群組時查它，否則 `GET /merge_requests?scope=all`
        - 以建立時間由新到舊排序，翻頁途中 MR 有更新也不會換頁；合併、關閉或新增仍會讓後面的移位
        - `result`：`items` (另有 `project_id`、`path`、`sha`、`user_notes_count`)、`filtered_out`、`page`、`next_page`、`truncated`；沒有頂層的 `project_id`、`path`
        - 逐筆以範圍與排除過濾，讀不到專案路徑的也濾掉；`filtered_out` 為這頁濾掉的筆數，帶 `search`、`labels` 時為 `null` (否則能試出範圍外 MR 的內容)
        - `truncated`：已到第 50 頁且該頁是滿的
- `list_branches` (`project`、`search`、`page`)：每筆 `name`、`commit`、`committed_date`、`protected` (讀不到時為 `true`)、`default`、`merged`
- `list_pipelines` (`project`、`ref`、`status`、`page`)：每筆 `id`、`ref`、`sha`、`status`、`source`、`created_at`、`updated_at`、`web_url`
- `list_labels` (`project`、`search`、`page`)：專案與上層群組的 label，每筆 `name`、`description`
    - `list_branches`、`list_pipelines`、`list_labels` 需要 `allow.review_mr` 或 `allow.process_issue`
- `read_mr` (`project`)：id 或 `group/project`
    - `iid`
    - `out_of_scope`：選用，使用者已核准讀範圍外的 MR
        - 只要 bot 看得到、repo 網址在設定的 GitLab 之下、未被排除
    - `section`：`overview` (預設)、`discussions`、`diff`
    - `offset`：選用，從 0 起算：`overview` 為檔案清單、`discussions` 為留言、`diff` 為檔案的起點
    - `path`、`line`：選用，只限 `diff`：只讀 `new_path` 或 `old_path` 相同的檔案；第一個檔案從第 `line` 行 (從 0 起算) 開始
    - `result`：共同：`project_id`、`path`、`in_scope`、`iid`、`sha`、`section`、`next`、`truncated`
        - 每次回傳約 24 KiB (位元組)；後面還有時 `next` 為下一次呼叫的參數 (`project`、`iid`、`section`、`offset`，`diff` 另有 `line`、`path`)，否則 `null`
        - `overview`：`discussion_notes` (非系統留言數)、`file_count`、`files_offset`、`files` (`old_path`、`new_path`、`new_file`、`deleted_file`、`renamed_file`、`incomplete`、`added`、`removed`、`lines`)
        - `overview` 且 `offset` 為 0：另有 `state`、`author`、`title`、`description` (≤ 12 KiB)、`source_branch`、`target_branch`、`web_url`
        - `discussions`：`total` 與非系統留言的 `index`、`discussion_id`、`author`、`created_at`、`file`、`body` (≤ 8 KiB)；至少一則
        - `diff`：`file_count` 與 `diffs`，每筆為檔案欄位加上 `lines` (總行數)、`from_line`、`to_line`、`diff` (這一頁的行)；至少一行
        - `diff` 每個檔案 ≤ 4 MiB、每行 ≤ 2 KiB
        - `truncated`：內容因上限截斷，或 GitLab 標記 `too_large`、`collapsed` (`incomplete`)，或討論、檔案達 500 筆；分頁不算
        - 區段錯置 (`path`、`line` 不是 `diff`)、未知區段、找不到 `path` 的檔案時拒絕
        - 文字清除控制字元
        - 需要 `allow.review_mr`
- 憑證遮蔽：`read_mr` 的 `diff`、`mr_versions` 的 `diffs`、`search_code`、`read_reports` 的憑證換成 `[redacted: 類別]` (`src/redact.rs`)
    - 有遮蔽時 `result` 另有 `redacted` (`at`、`kind`，這一頁顯示的，最多 50 處) 與 `redacted_count`
    - `at`：`<新路徑>:<行>`、`<舊路徑>:<行> (old version)` (刪除的行)、`job <名稱> log:<行>`、`output of test <名稱>:<行>`、`test name`、`test classname`、`test file`、`suite name`、`job name`、`job stage` (名稱本身含憑證)、`yaml_errors:<行>`
- `read_threads` (`kind`、`project_id`、`iid`)：任務的 MR 或 Issue
    - `note_offset`：選用，只回 `offset` 那一個討論串、從第 `note_offset` 則留言起 (用於前一頁標示 `next_note_offset` 的討論串)
    - `offset`：選用，討論串的起點 (從 0 起算)。`read_threads`、`read_issue`、`mr_versions`、`read_reports`、`search_code` 都分頁：一頁約 24 KiB (JSON 長度，至少一項)，`next_offset` 為下一頁的起點，最後一頁為 `null`
    - 機密 Issue (或沒有 `confidential` 欄位) 拒絕；Issue 的 internal note 不列出
    - `result`：`total`、`threads`：非系統留言的討論串 (`index` 為序號)、`next_offset`；`truncated` 在內容因上限截斷 (每則 8 KiB；一個討論串超過一頁時只留前面的留言) 或達 500 筆時為 `true`；超過 500 筆時保留最新的
        - `discussion_id`：hex，不合法時 `null`
        - `by_bot`：第一則留言是 `bot_username`
        - 一頁放不下的討論串：`note_offset` (這頁的第一則)、`omitted_notes` (略過的則數)、`next_note_offset` (其餘留言的起點，沒有時 `null`)
        - `resolvable`、`resolved`：任一則可解決時 `resolvable`；可解決的都已解決時 `resolved`
        - `file`、`line`、`replies` (第一則之後的留言數)、`notes` (`author`、`created_at`、`body`)、`omitted_notes` (一個討論串超過一頁時略過的則數)
        - 需要 `allow.review_mr` (MR) 或 `allow.process_issue` (Issue)
- `resolve_thread` (`project_id`、`iid`、`discussion_id`、`resolved`)：MR 的討論串
    - 重新讀取討論串：第一則非系統留言必須是 `bot_username`、討論串可解決
    - `discussion_id` 為 1..=64 個 hex 字元
    - `result`：`discussion_id`、`resolved`
        - 需要 `allow.comment`
- `mr_versions` (`project_id`、`iid`)
    - `from`、`to`：選用，兩個都給或都不給
    - `offset`：選用，`diffs` 的檔案起點
    - `result`：都不給：`versions` (`id`、`head_sha`、`base_sha`、`created_at`)、`truncated`
        - 都給：兩個版本必須是這個 MR 的，回傳 `from`、`to` (head SHA)、`file_count`、`diffs`、`next_offset`、`truncated`
        - `diffs` 為 `repository/compare` 的 `straight=true` (兩個 head 直接比較)，每個檔案 ≤ 16 KiB
        - GitLab 比對逾時 (`compare_timeout`) 時 `truncated` 為 `true`，另有 `note` 說明
        - 需要 `allow.review_mr`
- `read_issue` (`project`、`iid`)：範圍內的 Issue
    - `offset`：選用，留言的起點
    - `result`：`project_id`、`path`、`iid`、`state`、`author`、`title`、`labels`、`description` (只在 `offset` 為 0 時)、`web_url`、`note_count`、`notes`、`next_offset`、`truncated`
        - 機密 Issue (或沒有 `confidential` 欄位) 拒絕
        - `notes` 不含系統留言與 internal note；`description` ≤ 12 KiB，每則留言 ≤ 8 KiB
        - 需要 `allow.review_mr` 或 `allow.process_issue`
- `read_images` (`kind`：`mr`、`issue`、`project`、`iid`、`images`、`mode`)：描述與公開留言中的圖片
    - `images`：1 到 10 個編號 (標記 `[image <編號>: 檔名]` 的 12 個 hex 字元)；重複的只讀一次
    - `mode`：`trusted` (信任的使用者貼的)、`all`；`off` 時拒絕，沒帶或其他值也拒絕
    - `result`：`project_id`、`path`、`id`、`images`：每張為 `image`、`name`、`author`、`size`，或 `image`、`error`
        - 一張 ≤ 10 MiB，合計 ≤ 20 MiB
        - 機密 Issue 拒絕；internal note、系統留言、code block 內的不算
        - 需要 `allow.review_mr`；`issue` 為 `allow.review_mr` 或 `allow.process_issue`
- `image_data` (`id`、`offset`)：分段讀 `read_images` 取得的圖片，依 `images` 的順序接在一起；格式同 `repo_data`，最多保留 8 次的結果
- `read_reports` (`kind`：`mr`、`iid`、`logs`，`project_id` 與 `project` (id 或路徑) 剛好一個)
    - `logs`：`mode` (`all`、`failed`，其他為不給讀)、`exclude` (名稱或 stage，`*` 萬用字元)：哪些 job 的 log 可以讀
    - `offset`：選用，失敗測試 (或 `jobs` 的 job) 的起點
    - `pipeline`：選用，這個 MR 的 pipeline 或它同專案、同 commit 的 child pipeline；省略為最新的
    - `jobs`：選用，`true` 時改列 job，不讀報告
        - `result`：`pipeline` (`id`、`status`)、`job_count`、`jobs` (同 `failed_jobs` 的一筆，另有 `status`、`pipeline`、`log`：可不可以讀)、`next_offset`、`truncated`、`jobs_note`；`pipeline_count`、`pipelines` (最近 20 個) 只在 `offset` 為 0 時
    - `job`：選用，不與 `offset` 併用；這個 MR 任一 pipeline 的 job，任何狀態
        - `line`：選用，從第幾行起；省略為最後一段
        - `result`：`job` (同 `failed_jobs` 的一筆)、`log` (300 行、約 20 KiB、每行 ≤ 2 KiB)、`from_line`、`truncated`，帶 `line` 時另有 `next_line`
    - 每種 `result` 都有 `project_id`、`path`
    - `result`：MR 沒有 `head_pipeline` 時 `pipeline: null`
        - `pipeline`：`id`、`status`、`sha`、`coverage`、`yaml_errors` (≤ 2 KiB)
        - `failed_job_count`、`failed_jobs` (`id`、`name`、`stage`、`reason`、`allow_failure`，最多 20 個)、`job_logs` (以 job id 為鍵；前 3 個不允許失敗的，最後 40 行、約 4 KiB、每行 ≤ 512 位元組)、`jobs_note` (讀不到的原因) 只在 `offset` 為 0 時
        - `pipeline`、`tests` (`total`、`success`、`failed`、`skipped`、`error`)、`suites` (最多 100 個、合計約 8 KiB) 只在 `offset` 為 0 時
        - `failure_count`、`failures`：`failed` 或 `error` 的測試，`output` ≤ 2 KiB；`next_offset`
        - 來源為 pipeline 的 `test_report`；讀不到時 (`offset` 為 0) 原因在 `tests_note`，沒有 `tests`、`suites`、`failure_count`、`failures`
        - pipeline 在 fork 執行 (`project_id` 不同) 時不讀 report 與 job：只有 `pipeline` 與說明的 `note`
        - 需要 `allow.review_mr`
- `search_code` (`project`、`query`)：`query` 2..=200 字元，不可有控制字元
    - `offset`：選用，結果的起點
    - `result`：`project_id`、`path`、`results` (`path`、`line`、`data` ≤ 2 KiB)、`next_offset`、`truncated`
        - 範圍內的專案，GitLab 的 `scope=blobs` 搜尋，最多 50 筆
        - 需要 `allow.review_mr` 或 `allow.process_issue`
- `resolve_ref` (`project`、`rest`)：加入 Claude 的 skill、plugin 等時，把分支或 tag 解析成 commit SHA
    - `rest` 為 `<分支或 tag>[/<路徑>]`：空字串或 `HEAD` 為預設分支；第一段是 40 位小寫 hex 時直接使用；第一段是 7..=39 位小寫 hex 且不是分支或 tag 時，以 `GET /repository/commits/:ref` 解析，回傳的 commit 必須以它開頭，否則要求完整的 SHA；否則由長到短以 `GET /repository/commits/:ref` 嘗試 (分支名稱可含 `/`)，都沒有時錯誤
    - `result`：`project_id`、`path` (專案路徑)、`sha`、`file_path` (repo 內的路徑)
        - 範圍內的專案；需要 `allow.clone`
- `repo_files` (`project`、`sha`、`path`)：加入 Claude 的 skill、plugin 等 (`uran claude add gitlab:`、WebUI)
    - 範圍內的專案；`sha` 為 40 位小寫 hex；`path` 為 repo 內的相對路徑，空字串為整個 repo
    - 以 git 取得，見 [讀取 skill 的檔案](architecture.md#讀取-skill-的檔案)；最久 570 秒
    - `result`：`project_id`、`path`、`single_file`、`files` (`path`、`size`)、`id`
        - `path` 是檔案時 `single_file: true`，`files` 只有一筆、`path` 為檔名
        - 資料夾：`path` 之下的一般檔案 (100644、100755)，路徑相對於 `path`；symlink、submodule、不安全或只差大小寫的路徑整個拒絕
        - 最多 4096 個檔案，單檔 8 MiB，總計 64 MiB；清單放不進一行 (1 MiB) 時拒絕
        - 需要 `allow.clone`
- `repo_data` (`id`、`offset`)：分段讀 `repo_files` 取得的內容，所有檔案依 `files` 的順序接在一起
    - `result`：`hex`：從 `offset` 起最多 256 KiB
        - core 以已收到的長度為下一個 `offset`，直到等於 `size` 的合計；`offset` 超出時拒絕
        - oberon 在記憶體中保留最近 3 份，讀到結尾或斷線時清除；已清除的 `id` 為錯誤
        - 需要 `allow.clone`，專案仍要在範圍內
- `comment` (`kind`、`project_id`、`iid`)
    - `body`：core 已清洗，≤ 512 KiB
    - `position`：選用，只限 MR：`path`、`line`、`side` `new`|`old`
        - 依 MR 的 `/diffs` 補上改名檔案的 `old_path`，未變更的行同時給 `old_line` 與 `new_line`；查不到時只給指定的一側
        - `sha` 選用 (40 位小寫 hex)：審查時的 MR head。與目前的 head 不同時，以 `/versions` 找出該版本，用它的 base、start、head 與 diff 定位；不是這個 MR 的版本時拒絕
    - `reply_to`：選用，回在這則留言的 thread
        - 不可與 `position` 同時
    - `discussion`：選用，回在這個 thread (hex id，不分大小寫)；不可與 `position`、`reply_to` 同時
        - 不在這個 MR、Issue，或只有系統留言時為錯誤
        - thread 是公開的而留言要 internal (設定、`internal`，或 `context_note` 的 thread) 時拒絕，不改發新的留言；`draft` 不擋
    - `context_note`：選用，觸發任務的留言
    - `internal`：選用，只接受 `true`：一律 internal (core 在啟動後存檔改回 `comment_visibility = internal` 時帶)
    - `draft`：選用，`true` 時建立 bot 的 draft note (`POST …/draft_notes`)，不發出 (`gitlab.mr.comment_draft`)
        - 只限 MR；`reply_to` 轉成 `in_reply_to_discussion_id`，`position` 同上
        - draft note 沒有 internal，使用者送出後是公開留言
    - `result`：`note_id`；`draft` 時為 `draft_id`、`draft: true`
        - 新的 thread 或行上留言時，`context_note` 所在的 thread 是 internal 或查不到，一律 internal
- `comment_check`：參數與檢查同 `comment`，不寫入；`result` 為 `checked: true` (core 請求核准之前，不經過 core 的重送保護)
- `review` (`project_id`、`iid`、`action`)
    - `action: approve`、`unapprove`：需 `allow.approve`
        - core 已取得使用者核准，或設定為自動核准
        - `expect_sha`：approve 必填，核准時的 MR HEAD，不同就拒絕
        - 不可帶 `body`
    - `action: reviewed`：需 `allow.comment`
        - `body`：core 已清洗，≤ 512 KiB。省略時 (`gitlab.mr.reviewed_note` 關閉) 不建立 draft，清除殘留後只 `bulk_publish`；不可和 `keep_drafts` 同時
            - 之後 `GET …/reviewers`：bot 的狀態不是 `reviewed` 或讀不到時，`result` 附 `warning`
        - 不可帶 `expect_sha`
        - 先 `GET …/draft_notes` 列出 bot 在這個 MR 殘留的 draft
        - 逐一 `DELETE …/draft_notes/:draft_note_id`，刪除失敗就中止
        - 再 `POST …/draft_notes` 帶 `note`，之後 `POST …/draft_notes/bulk_publish`
        - `bulk_publish` 帶 `{"reviewer_state": "reviewed"}`：送出審查並把 bot 的 reviewer 狀態設為 Reviewed
        - bot 不是 reviewer 時，GitLab 忽略這個欄位
        - 送出失敗時 `DELETE` 剛建立的 draft，回傳錯誤；建立 draft 失敗或 draft 已刪除時什麼都沒有公開，不標示 `may have been applied`
        - 送出的結果不明 (5xx、逾時) 而 draft 已不存在：視為已送出，回傳成功
        - `keep_drafts: true` (`gitlab.mr.comment_draft`)：已有 draft 時拒絕，不刪除 (等使用者送出或刪除)
        - 這時不 `bulk_publish`：只以 `PUT …/draft_notes/:draft_note_id/publish` 送出剛建立的那一則
        - 之後 agent 並行建立的 draft 不會一起送出；不設 reviewer 狀態
    - `result`：`action`、`sha`：目前的 MR HEAD
- `drafts` (`project_id`、`iid`)：WebUI：bot 在這個 MR 的 draft note，範圍內才可以
    - `result`：`total`；`drafts`：最多 20 則 `{id, note, truncated, path, line, reply}`
        - `note` 移除隱藏字元，最多 10000 個字元 (`truncated`)；`path`、`line` 為程式碼行上的 draft
        - 500 則以上時拒絕
- `draft_publish` (`project_id`、`iid`、`draft_ids`)：WebUI：使用者看過的 draft，1 到 20 個正整數，不可重複
    - 需要 `allow.comment`
    - 重新 `GET …/draft_notes`，有一個 id 不在這個 MR 的 bot draft 清單中就整批拒絕 (一則也不送)
    - 逐則 `PUT …/draft_notes/:draft_note_id/publish`，不用 `bulk_publish` (之後才建立的不送；不改 reviewer 狀態)
    - 中途失敗時停止，之後的不送；回傳結果 (不是錯誤)，`failed` 為原因
    - 送出 (`PUT …/publish`) 回 5xx 時不重試 (可能已送出)；429 後重試得到 404 時標示 `may have been applied`
    - `result`：`published`：確定送出的數量；`total`：要送出的數量；`failed`：中途失敗的原因 (全部送出時沒有)
- `draft_delete` (`project_id`、`iid`、`draft_id`)：WebUI：`draft_id` 要在這個 MR 的 bot draft 清單 (`GET …/draft_notes`) 中，不在就拒絕
    - `result`：`deleted`
- `mr_head` (`project_id`、`iid`)
    - `result`：`sha`，core 以此綁定 approve 的核准
        - 需要 `allow.approve`
- `merge_check` (`project`、`iid`)：agent 要合併的 MR 的現況，core 以此請使用者核准
    - `result`：`project_id`、`path`、`title`、`source_branch`、`target_branch`、`sha`、`pipeline` (沒有時為 `null`)、`unresolved` (未解決的討論串，最多讀 500 串；還有時 `unresolved_more` 為 `true`)、`approved`、`approvals_left`、`squash`、`remove_source_branch`
        - 不是開啟中，或 `detailed_merge_status` 不是 `mergeable` 時為錯誤
        - 需要 `allow.merge` 與 `allow.review_mr`
- `merge` (`project_id`、`iid`、`sha`、`target_branch`、`squash`，都必填)
    - 送出前重讀：`sha`、`target_branch` 與 GitLab 目前的不同、不能合併時拒絕；合併時帶 `sha`，之後有新的 push 時 GitLab 拒絕
    - 回應遺失時重讀，已合併且是同一個 `sha` 才算成功
    - `result`：`merged`、`sha`、`target_branch`；需要的權限同 `merge_check`
- `set_state` (`kind`、`project_id`、`iid`)
    - `state`：`queued`、`awaiting-approval`、`reviewing`、`working`、`done`、`needs-human`、`cancelled`、`declined`、`expired`、`skipped`
    - `reply`：選用，core 的固定通知，需要 `allow.comment`
        - bot 已發過同樣的內容時不再發
    - `reply_to`：選用；確定沒有送出時 (找不到 thread、GitLab 拒絕) 另發一則，可能已送出 (5xx、逾時) 時回傳錯誤
    - `result`：`state`
        - `state_labels` 開啟時加上 `agent::<state>`、移除其他 `agent::` label
        - 範圍內才可以
- `issue_update` (`project_id`、`iid`)
    - `add_labels`、`remove_labels`：合計 ≤ 20
        - 加入的 label 必須已存在：以 `GET …/labels?search=` 查詢，名稱完全相同才算；結果 500 筆以上又沒找到時拒絕
    - `state`：選用，`close`、`reopen`
        - 三項都沒有要改時拒絕
    - `result`：`updated`
- `set_labels` (`kind`、`project_id`、`iid`)：`kind` 為 `mr`、`issue`
    - `add_labels`、`remove_labels`：合計 1..=20；加入的檢查同 `issue_update`
        - 需要 `allow.mr_update` (MR) 或 `allow.issue_update` (Issue)
    - `result`：`updated`；GitLab 回應的 label 與要求的不同時為錯誤
- `set_labels_check`：參數與檢查同 `set_labels`，不寫入；`result` 為 `checked: true` (core 請求核准之前)
- `pipeline_check` (`project` (id 或路徑)、`iid`、`action`)：`action` 為 `retry` (重跑最新 pipeline 失敗的 job)、`new`；只檢查，不寫入 (core 請求核准之前)
    - 拒絕：MR 不是開啟中、來自 fork、來源分支不存在或受保護、最新的 pipeline 還沒結束或在 fork 執行、`retry` 而最新的不是 `failed`、`canceled`
    - `result`：`project_id`、`path`、`iid`、`author`、`sha`、`pipeline`、`pipeline_sha` (最新的，沒有時為 `null`)
    - 需要 `allow.pipeline`
- `run_pipeline` (`project_id`、`iid`、`action`、`sha`、`pipeline`)：檢查同上；`sha`、`pipeline` 和現在的不同時拒絕
    - `result`：`pipeline`、`status`
- `mr_update` (`project_id`、`iid`)
    - `add_reviewers`、`remove_reviewers`：合計 1..=10
        - 加入的只能是 MR 的觸發者、信任的使用者或 bot，oberon 再檢查一次
        - 需要 `allow.mr_update`
    - `result`：`reviewers`：設定後的人數；GitLab 回應的人與送出的不同時為錯誤
        - 保留其他既有的 reviewer
- `push` (`agent`、`project_id`、`branch`)
    - `repo`：agent 資料夾內的相對路徑，core 確認是這個 agent 登記的 repo
    - `secret_digests`：`secret` (第幾個秘密，每個秘密的第一筆是原文)、`len`、`rk`、`sha256`，最多 6000 筆
        - `rk` 為 mod 2^32、base 257 的 rolling hash
    - `allow_ci`：必填，改到 CI 已核准
    - `allow_large`：選用，使用者已核准空專案的第一次 push 或超過一般上限
    - `expect_head`：選用
    - `allow_force`：選用，不是 fast-forward 也 push
    - `expect_replaces`：選用，核准時 GitLab 上的分支，不同就拒絕
    - `allow_foreign`：選用，使用者已核准 (或設定為允許) 推到別人的分支
    - `own_head`：選用，uran 建立的分支最後一次由 uran 推上的 commit (core 的紀錄)；格式不對時忽略
    - `confirm`：選用，每次 push 都要核准 (`gitlab.approval.push = "ask"`)
    - `notify_shapes`：選用，key 形狀只通知不擋下 (`gitlab.push_key_shapes = "notify"`)；已設定的秘密依 `secrets`
    - `secrets`：選用，內容含已設定的秘密時 `block` (預設)、`ask`、`notify` (`gitlab.push_secrets`)
    - `allow_secrets`：選用，使用者核准的 `secret_id`；現在的命中不同時不推，重新回報
    - `allow_unscannable`：選用，使用者核准的 `unscannable.id`；現在的清單不同時不推，重新回報
    - `ci_merge_base`：選用，CI 檔和 merge base 比對 (`gitlab.push_ci_merge_base`)；沒有時照嚴格的規則
    - `merge_own_only`：選用，不掃 merge 進來、已在 GitLab 上的內容 (`gitlab.push_merge_own_only`)；沒有時全部掃
    - `static_scan`：選用，掃描新增與修改的行 (`gitlab.static_scan`、`github.static_scan`)；帶 `expect_head` 時不掃
    - `lockfiles`：選用，取出改到的 lockfile (`sca.enabled`)；帶 `expect_head` 時不取
    - `hold_lockfiles`：選用，有改到 lockfile 時不 push，先回報原因 `packages` (有 `sca.license_*` 為 `ask`)
    - `result`：見下表
- `create_mr` (`project_id`、`title`)
    - `branch`：已存在於 GitLab，不可是預設分支；名稱不限前綴，規則見 [push 的分支](../../../docs/gitlab/README.md#push-的分支)
        - 有別人開的開啟中 MR 時拒絕
        - bot 已開過同一個目標的 MR 時回傳它 (`existing: true`)，不再建立；目標不同時拒絕
    - `target_branch`：選用，預設為預設分支
    - `description`：core 已清洗
    - `result`：`iid`、`web_url`，回傳既有的 MR 時另有 `existing`
        - 專案有 `uran-agent` label 時加在 MR 上 (以 `search` 查詢)

`push` 的結果：

| 情況 | result |
|---|---|
| 已 push | `branch`、`head`、`commits`、`new_branch`、`ci_files`、`ci_base`、`forced` |
| | `shape_hits`：`notify_shapes` 時的 key 形狀；`pushed_secrets`、`secret_count`：核准過或 `notify` 時的已設定的秘密 (格式同 `secret_hits`) |
| 遠端分支已是同一個 commit (前一次 push 已完成) | 同上，`commits: 0`、`up_to_date: true`，不推送 (每次 push 都要核准時也不需核准；別人的分支沒有核准時為錯誤) |
| 含不能核准的秘密或 key 形狀，不 push | `needs_approval`、`reasons: ["secret"]`、`head`、`secret_hits` (最多 20 處，見下) |
| 需要核准，不 push | `needs_approval`、`reasons`、`head`、`commits`、`bytes`、`ci_files`、`ci_primary`、`ci_base` |
| | `replaces`：force 時被覆蓋的 commit，否則 `null` |
| | `unscannable`：有這個原因時的 `id`、`count`、`commits` (最多 50 筆 `{commit, why}`，`why` 為 `encoding` 或 `header`) |
| | `secret_id`、`secret_hits`、`secret_count`：含已設定的秘密且 `secrets` 為 `ask` 時的識別 (所有命中的 sha256)、位置與總數 |
| | `foreign_mr`、`foreign_author`：別人開的 MR 的 iid 與作者，否則 `null` |

「已 push」與「需要核准」在有要求時另有 `static_scan`、`lockfiles`。

`secret_hits` 的每一處 (不含秘密或該行的內容)：

- `section`：`diff` 最終差異、`commit` 某個 commit 的差異、`message` commit 訊息與 header (含作者)、`branch` 分支名稱
- `commit`：`commit`、`message` 時的 commit
- `file`、`line`：新版本的路徑 (git 的寫法) 與行號，`message`、`branch` 時沒有；秘密在路徑本身時 `file` 固定為 `(a path that contains a secret)`，沒有 `line`
- `kind`：`secret` 或 key 形狀的前綴 (`glpat-`、`PRIVATE KEY` 等)
- `merge`：`section` 為 `commit` 且是 merge commit 時為 `true` (內容可能來自併入的分支)，否則沒有
- `digest`：`secret` 時命中的是第幾個秘密 (`secret_digests` 的 `secret`)，core 換成秘密的名稱，只給管理者

- `ci`：改到 CI 且 `allow_ci = false`
- `initial`：空專案的第一次 push：預設分支還不存在
- `large`：超過 50 個 commit 或 50 MB
    - 核准後的絕對上限 5000 個 commit、500 MB
- `force`：既有分支不是祖先、分支符合 `force_push_branches`，且 `allow_force = false`
    - 不符合 pattern 時直接拒絕
- `unscannable`：有宣告 UTF-8 以外的 `encoding` 或 header 讀不懂的 commit，且 `allow_unscannable` 不是現在的 `unscannable.id` (所有這類 commit 與原因的 sha256)
- `secret`：含已設定的秘密、`secrets` 為 `ask`，且 `allow_secrets` 不是現在的 `secret_id`。沒有 `secret_id` 時不能核准 (`block`、key 形狀、分支名稱、掃描不完整、命中 10,000 處以上)
- `foreign`：別人的分支，且 `allow_foreign = false`：有不是 bot 開的開啟中 MR，或已存在、不在 `branch_prefix` 與 `extra_branch_prefixes` 內、也不是 uran 最後推上的 commit
    - 限同一個專案的來源分支
    - 來源專案明確不同 (fork) 的 MR 不算；判斷不出來源專案、作者名稱不合法時直接拒絕
    - 仍不可是預設分支

`ci_base` 是比對 CI 檔的基準 `{kind, commit}`：`branch` (GitLab 上的這個分支)、`default` (預設分支)、`merge_base`、`branch_and_merge_base` (與分支不同，且與 merge base 不同或分支自己改過的才算，`commit` 為 merge base)、`empty` (空專案，`commit` 為 `null`)。

`ci_primary` 是 `ci_files` 中的 CI 設定本身，core 排在核准摘要最前面。根設定在前，其次是 `.gitlab-ci.yml` 與 `local:` 引用的檔案。根設定指自訂的 `ci_config_path` 或 `.gitlab-ci.yml`。

#### `static_scan` 的結果

沒有掃描時為 `{error}` (原因)。有掃描時不含程式碼：

- `counts`、`tests`：各類別的數量，測試程式另計
- `hits`：最多 100 筆 `{cat, file, line, test}`，先列測試程式以外的與 `supply`、`secret`、`hidden`、`prompt`、`agent`
- `omitted`：沒有列在 `hits` 的數量
- `unscanned`：沒有掃描的檔案數

#### `lockfiles` 的結果

- `{id, count}`：改到的 lockfile 寫在 oberon 自己的暫存目錄，共 `count` 個；取出失敗時為 `{error}`
- core 以 `exec <oberon 的容器> /oberon lockfiles <id>` 讀走並刪除，再交給 [cressida](../../cressida/docs/protocol.md)；內容不經過控制通道
- 內容為 `[{path, old, new, manifest}]`：變更前後的內容，與同一個資料夾的 `package.json`

### WebUI 的請求

[GitLab 頁](../../../docs/web/gitlab.md)用。範圍檢查同 `resolve_project`，機密 Issue 拒絕，不檢查 `allow.*`。文字清除控制字元，上限同 GitLab 頁的文件。

- `web_list` (`kind`、`project`、`state`、`search`、`labels`、`author`、`page`)：每頁 50 筆
    - 整頁都在範圍外時往下讀，最多 5 頁；`next_page` 為實際讀到的下一頁
    - `result`：`items` (`project_id`、`path`、`iid`、`title`、`state`、`author`、`created_at`、`updated_at`、`labels`、`user_notes_count`、`web_url`；MR 另有 `draft`、`sha`)、`page`、`next_page`
- `web_item` (`kind`、`project_id`、`iid`、`section`、`page`、`search`)：`section` 為 `overview`、`commits`、`pipelines`、`changes`、`labels`；結果帶專案的 `path` (core 再確認範圍)
    - `labels`：專案可用的 label (含上層群組的) 的名稱、顏色、說明，最多 200 個；`search` (1..=100 字元) 只取符合的，`more` 表示可能還有更多
    - `overview`：描述、屬性 (assignee、reviewer、label、milestone、到期日)、討論串 (`discussion_id`、`resolvable`、`resolved`、留言的 `note_id`、`author`、`created_at`、`body`、`internal`、`file`、`line`)；MR 另有 `source_branch`、`target_branch`、`sha`、`detailed_merge_status`、`head_pipeline`、核准數與核准者、`force_remove_source_branch`
        - `description_stripped`：描述有不可見的字元被移除 (例如組合 emoji 的 ZWJ)；以這份描述 `edit` 會從 GitLab 移除它們
    - `pipelines`：`jobs` 最多 100 個，`jobs_more` 表示可能還有更多；讀不到 job 時原因在 `jobs_error`，`items` 照列；在 fork 執行的 pipeline 標 `fork`，不讀它的 job，`retry_pipeline` 也拒絕
- `web_milestones` (`project_id`、`search`)：專案可用的 milestone (含上層群組的)，只列進行中的，最多 100 個；`search` (1..=100 字元) 只取符合的
    - `result`：`items` (`id`、`title`、`group`：是群組的)、`more` (可能還有更多)、`project_id`、`path` (core 再確認範圍)
- `web_mine` (`tab`)：`review`、`mine`、`assigned`、`mention`，每個最多 50 筆，欄位同 `web_list`
    - `mention`：bot 的 To-Do (`pending` 與 `done`)，`action` 為 `mentioned`、`directly_addressed`，最近 30 天
- `web_watch` (`items`：1..=200 個 `{kind, project_id, iid}`)：每項的專案 `path`、`title`、`updated_at`、`user_notes_count`、`state`、MR 的 `sha` 與 `head_pipeline` 狀態；不存在、範圍外或機密的標 `gone`
    - 專案的 MR、Issue 讀不到 (403，或清單 404) 時不回傳它的項目；其他專案照常
- `web_update` (`kind`、`project_id`、`iid`、`action`、參數)：`action` 與參數同 GitLab 頁的 `POST /api/gitlab/update`
    - `merge` 失敗時重讀 MR：已 merge 且 HEAD 等於 `sha` 時視為成功
    - `comment`、`edit` 的內容由 core 清洗後交來，oberon 不再改寫
    - `approve`、`unapprove`、`merge` 帶 `sha`，GitLab 的 MR HEAD 不同時拒絕
    - `merge`：`detailed_merge_status` 不是 `mergeable` 時拒絕，不送出
    - `resolve` 不限 bot 的討論串；`delete_note` 只限 bot 的留言
    - `labels` 的 `add` 先確認專案有這個 label，不存在時拒絕 (GitLab 會自動建立)
    - `edit` 帶 `updated_at`，GitLab 上較新時回 `conflict`
    - `result`：`ok`，或 GitLab 的錯誤 (狀態碼與訊息，≤ 500 字元)

### GitHub 的請求

`oberon serve-github` 使用同樣的連線、格式與回覆，沒有事件中的 `new_task`、`poll`。只有下列 op。

除了 `mirror_remove`，每個請求都帶 `jwt` (core 剛簽的 JWT)。以 `project_id` 操作的另帶 `path` (`owner/repo`)。`project_id` 是 GitHub 的 repo id 加 2^52。

- `init` (`jwt`、`app_id`、`scope`、`allow`、`branch_prefix`、`extra_branch_prefixes`、`force_push_branches`、`keep_repo_claude`)
    - `scope`：`groups` 為擁有者，`project_paths` 為 `owner/repo`；不接受 `project_ids`
    - `allow`：`clone`、`push`、`create_mr`，缺一就拒絕
    - 先以 `GET /app` 確認 JWT 屬於 `app_id`
    - `result`：`{"app": "<App 名稱>"}`
- `resolve_project` (`project`、選用 `purpose`：`link`、`create_mr`)
    - `result`：`{"project_id", "path": "github:<owner>/<repo>", "public"}`
- `clone`、`push`：參數與結果同上面的同名 op
    - `push` 另有選用的 `allow_public` (預設 `false`)：repo 是公開的而沒有它時，不推送，回報需要核准
- `create_mr` (`project_id`、`branch`、`title`、`description`、選用 `target_branch`、`allow_public`)
    - 公開的 repo 沒有 `allow_public` 時拒絕
    - `result`：`{"iid", "web_url"}`；已有相同的 PR 時加上 `"existing": true`
- `mirror_remove` (`project_id`)：同上

## 事件

| 欄位 | 說明 |
|---|---|
| `source` | `gitlab` |
| `kind` | `mr` 或 `issue` |
| `project_id`、`iid`、`todo_id` | 數字 |
| `path` | 專案路徑 `group/project`，core 依此檢查群組範圍 |
| `note_id` | 被 @ 的留言，可省略 |
| `author` | 觸發者的 username，在 `trigger_users` |
| `creator` | MR 或 Issue 的建立者 |
| | 不在 `trigger_users`、`trusted_users` 時，只在 `allow_untrusted_creators` 下送出 |
| `title` | 單行、最多 150 字元、已清除控制字元 |
| `label_event` | label 觸發：加 label 的事件 id |
| | `todo_id` 為 0 |
| `head_sha` | label 觸發的 MR 審查的 commit |
| | core 依此去重，新的 commit 是新的任務 |
| `changes`、`mr_sha` | MR 變更的檔案數 `changes_count` 與目前的 HEAD |
| | core 依 `gitlab.mr.max_changed_files`、`large_mr` 判斷 |
| `web_url` | 只保留設定的 GitLab 之下的網址，其他為空字串 |

core 寫入 Task List 後回 `ok: true`，oberon 才把 To-Do 標為 done，並依 `state`、`reply` 標示狀態與回覆。已存在、併入進行中的任務、依設定略過時也一樣。30 秒內沒有確認視為失敗，下次輪詢重送。

oberon 自己略過的 To-Do (見[輪詢結果](#輪詢結果-poll)的 `reason`)：`action`、`disabled`、`trigger_off`、`scope`、`untrusted_trigger`、`untrusted_creator` 也標為 done，不在 bot 的 To-Do 清單累積 (之後改設定也不會再處理這些 To-Do)；`before_since`、`role`、`confidential` 保留。bot 與使用者是同一個帳號時，這些 To-Do 也會從使用者的清單消失。

### GitLab API 呼叫 (`api`)

oberon 記錄每個 GitLab API 呼叫，每 5 秒送出一次，core 寫進主機稽核 `gitlab_api`。

- 沒有連線時留到下次，最多 2000 筆，超過時丟掉最舊的並計入 `dropped`。
- 一行最多 500 筆，超過時分成多行。
- core 收到格式不對、未知欄位或超過 500 筆時中斷連線。

<!-- -->

- `calls`：`[{ts_ms, method, path, status, ms}]`，不含 body 與 token
    - `method`：`GET`、`POST`、`PUT`、`DELETE`、`HEAD`
    - `path`：`/` 開頭、不含 query、≤ 512 字元的可見 ASCII
    - `path` 的 `?` 之後捨棄
    - `status`：HTTP 狀態碼，連線失敗為 0
    - `ms`：耗時
- `dropped`：上次送出後丟掉的筆數，core 寫進 `gitlab_api_dropped`

### 輪詢結果 (`poll`)

每次輪詢後送出一次，連線中斷時丟棄。

- core 寫入 `state/gitlab-poll.json` 給 `uran status`。
- 略過的 To-Do 與錯誤在改變時寫進 daemon.log。
- 格式不對、未知欄位或略過超過 100 筆時中斷連線。

<!-- -->

- `ok`、`error`：輪詢是否成功，與失敗時的錯誤
    - 錯誤含 GitLab 的路徑與狀態碼，不含 token
- `todos`、`tasks`：待處理的 To-Do 數、這次交給 core 並確認的任務數
- `skipped`：這次新略過的 To-Do，最多 100 筆
    - 每個只回報一次，收到新的 `init` 後重新回報
    - `todo_id`、`reason`、`kind`、`project`、`iid`、`user`
    - `kind` 為 `mr`、`issue`、`other`
    - `user`：觸發者

條件見[輪詢](architecture.md#輪詢)。

| `reason` | 說明 |
|---|---|
| `action` | 不是會處理的類型 |
| `disabled` | 該類型關閉：`allow.review_mr`、`process_issue` |
| `trigger_off` | 這種 To-Do 觸發關閉：`mr.triggers`、`issue.triggers` |
| `scope` | 專案不在範圍內 |
| `untrusted_trigger` | 觸發者不在 `trigger_users` (`trusted_users` 不算)，bot 本身也依名單判斷 |
| `before_since` | 早於 `since` |
| `role` | 觸發者在專案不是 Developer 以上，或 token 讀不到成員 |
| | 之後不再重查，直到下一次 `init` |
| `untrusted_creator` | 建立者不在 `trigger_users`、`trusted_users`，且不允許不受信任的建立者 |
| | 同上，不再重查 |
| `draft` | 草稿 MR |
| `excluded` | `skip-ai` |
| `confidential` | 機密 Issue (To-Do 與 label 觸發；欄位缺少時視為機密) |
| `too_many_events` | label 事件 500 筆以上，無法確認觸發者 |
| `rate_limited` | 每小時超過 20 個 |

- `draft`、`excluded`、`too_many_events`、`rate_limited` 只用於 label 觸發；label 觸發的略過 `todo_id` 為 0。

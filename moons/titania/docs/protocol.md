# 協定

## 前端 API 的回應

請求的路徑、參數與必帶的 header 見 [docs/web/api.md](../../../docs/web/api.md#前端-api)。這裡是回應的 JSON 結構，與 `web/src/api` 一致。view 的欄位見 `proto` 的 `wire`、`agents` 模組。

- `POST /api/login` `{user, password}`：`{csrf}` + `Set-Cookie`
- `GET /api/session`：`{user}`
- `POST /api/logout`：`{}` + `Clear-Site-Data` + 以 `Max-Age=0` 清除 cookie
- `GET /api/overview`：`{status: StatusView, approvals: ApprovalView[], agents: AgentView[], events: AuditEntry[]}`
    - `approvals` 為待核准的項目
    - `events` 為最近 24 小時的主機稽核，最新的 10 筆
    - 不含查看類事件：`web_view`、`web_view_suppressed`
    - `audit.query` 帶 `exclude_views: true`，core 在篩選與分頁前排除
    - `exclude_views` 只用於主機稽核；任務稽核帶 `true` 時 core 拒絕
    - 寫入後清除快取
- `GET /api/agents`：`AgentView[]`：`{name, state, task_id, task_title, environment, sessions, stuck_task, configured, icon, modes, coordinates, thread_depth, effort, remote?}`
    - `remote` (開著遠端控制時才有)：`{state, message?, url?, chats: [{title, last_ms}]}`；`state` 為 `starting`、`on`、`login`、`setup`、`terminal`、`retry`，`url` 只接受 `https://claude.ai/code` 開頭 (之後限英數與 `/?=&_-`，300 字元內)，不符時整份拒絕
    - `configured` 為 `false`：已從設定移除、但還有 session、claim 中的任務或待核准的名稱
    - `state` 為 `waiting`、`working`、`session`、`idle`、`off`
- `GET /api/agents/remote-chat?name=&id=`：`{title, last_ms, events, truncated}`；`events` 同 `GET /api/chats/events`，`truncated` 為前面還有沒列出的
- `GET /api/agents/detail?name=`：`AgentDetail`：`{name, environment, model, permission_mode, coordinates, modes, thread_depth, effort, approves, icon, parallel, compact, disabled_tools, compact_tokens, context_1m, subagent_model, read_gate, pending_approvals?, pending_per_action?, quota_resume?, remote, memory, settings, memory_sha256, settings_sha256, usage: {tools: [{name, count, failures}], skills: [{name, count}], tokens: [{model, input, output, cache_read, cache_creation, turns}], last_ms, hook_warning}}`
    - `model` 為 `null` 時用 Claude Code 的預設；`permission_mode` 為 `null` 時沿用 settings.json
- `GET /api/environments`：`EnvironmentView[]`：`{name, domains_mode, domains, packages_mode, npm, nuget, pypi, package_requests, lifecycle, idle_minutes, memory, effective_domains, effective_packages, agents, container, forwards, ssh, secrets, mcp, settings, claude_edit}`
    - `secrets`：`[{name, about, ready}]`，不含值
    - `ssh`：`[{name, destinations, fingerprint, authorized_key}]`；私鑰讀不到時後兩個為 `null`
    - `container` 為 `running`、`stopped`、`unknown`
    - `forwards` 為永久轉送的 port
    - `claude_edit` 為 `{phase, minutes, until_ms, proposal}` 或 `null`
    - `phase` 為 `pending_on`、`on`、`pending_off`、`review`
    - `proposal` 只在 `review` 時為 `{settings, memory, lost, risky}`
- `GET /api/quota`：`QuotaView`：`{agent, updated, five_hour, seven_day}`，沒有回報時全部為 `null`
    - `five_hour`、`seven_day` 為 `{used, resets_at}` 或 `null`：`used` 為 0..=100 的整數，`resets_at` 為 epoch 秒
- `GET /api/usage?range=&agent=`：`UsageView`：`{from_ms, bucket_ms, trend, sessions, agents, session_count, models, tools, skills}`；`range` 為 `1h`、`5h`、`24h`、`7d`、`30d` (60、60、24、28、30 格)；`agent` 為空字串 (全部) 或 Agent 名稱
    - token 為 `{input, output, cache_read, cache_creation, cache_creation_1h}`；金額為 `cost_micro_usd` (整數)
    - `sessions` 每筆 `{agent, session, title, model, first_ms, last_ms, tokens, cost_micro_usd, turns, tools, tool_failures}`，最多 200 筆
    - `models` 每筆 `{model, tokens, cost_micro_usd}`；`tools` 每筆 `{tool, count, failures}`，最多 50 筆
    - `skills` 每個 Agent 的每個 skill 一筆 `{agent, skill, count, typed, failures, last_ms}`，最多 200 筆；`count` 含 `typed` (使用者輸入 `/名稱`) 與 `failures`
- `GET /api/usage/session?agent=&session=`：`UsageSessionView`：`{found, main, subagents}`；`main` 與每個 subagent 為 `{id, calls, sampled, total, cost_micro_usd, peak_context, compactions, large_results, tools, truncated}`
    - `calls` 每筆 `{ts_ms, model, tokens, context, tools}`，最多 5000 點 (超過時取樣，`sampled: true`)
    - `large_results` 為超過 1 萬字元的 tool 結果 `{ts_ms, tool, chars}`；`tools` 為 `{tool, count, chars, max_chars}`
- `GET /api/dashboard?range=`：`DashboardView`：`{from_ms, bucket_ms, trend, approvals, agents, reviews, decoys, agent_meta, env_ips, security, gitlab, gitlab_counts, gitlab_polled_ms, repos, system}`
    - `trend` 為 `[{done, failed, approvals}]`，由舊到新，每格 `bucket_ms` (1 小時 60 格、24 小時 72 格、7 天 84 格)
    - `approvals` 為 `{requested, decided, avg_response_s, expired}`；`avg_response_s` 沒有決定時為 `null`
    - `agents` 為 `[{name, run_ms, done, failed, tools, tool_failures, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, cost_micro_usd, strip}]`，只列範圍內有活動的；`strip` 每格 0 沒有、1 有活動、2 等核准、3 tool 失敗
    - `reviews` 為最近 20 份 checklist `[{agent, name, repo, items, tagged, tags}]`
    - `decoys` 為誘餌檔的鎖 `[{environment, path, events, at}]`，鎖檔讀不到時為 `null`
    - `agent_meta` 為設定中的 Agent `[{name, environment, model, repos}]`，`repos` 為登記的 repo 數；`env_ips` 為 Environment 的固定 IP `[{environment, ip}]`
    - `security` 為最近 7 天的安全事件，新到舊，最多 100 筆 `[{ts_ms, kind, target, action, environment, detail}]`；`kind` 為 `decoy`、`watch_failed`、`login_failed`、`secret`；`action` 為 `stopped`、`stop_failed`、`unwatched`、`refused`、`suppressed` (登入失敗超過每分鐘上限)、`blocked`；`environment` 為誘餌的 Environment，`detail` 為監看失敗的原因或登入失敗的次數 (沒有時為空字串)
    - `gitlab` 為範圍內的 GitLab 操作，新到舊，最多 200 筆 `[{ts_ms, kind, op, project, agent, result, iid, detail, reason, source}]`；`kind` 為 `issue`、`mr`、`push`、`pull`、`other`，`result` 為 `ok`、`pending`、`error`；`iid` 為 MR 或 Issue 的編號 (沒有時為 `null`)，`detail` 為動作 (review 的 action、push 的分支等)，`reason` 為被拒或失敗的原因 (沒有時為空字串)，`source` 為任務的來源 `mr`、`issue`、`repo` (沒有任務時為空字串)；`gitlab_counts` 為範圍內各類型的數量 `{issue, mr, push, pull, other}` (截斷前)；`gitlab_polled_ms` 為最後一次 GitLab API 呼叫
    - `repos` 為 agent 登記的 repo `[{agent, path, project, created_ms, state, ahead, dirty, index_only, updated_ms, bytes}]`；`state` 為 `synced`、`diverged`、`no_remote`、`detached`、`unknown`；`ahead` 為未推送的 commit 數、`dirty` 為有沒有未提交的變更 (已追蹤的檔案、未追蹤的、只加進 index 的)，算不出來時為 `null`；`index_only` 為 `dirty` 只因 index 改過還沒寫成 tree；`updated_ms` 為 `.git` 的 index、HEAD 的修改時間；`bytes` 讀不到、檔案太多或還沒算好時為 `null`
    - `system` 與 `trend` 同格數：每格為 `{cpu, ram, swap, disk}` (取樣的平均，千分比 0..=1000 或 `null`)，沒有取樣的格為 `null`
    - agent 寫的文字：名稱類最多 100 字元、`text` 最多 300 字元，隱藏字元已換掉
- `GET /api/mirrors`：`MirrorView[]`：`{project_id, project, bytes, fetched_ms, repos}`
- `POST /api/mirrors/delete` `{project_id}`：`{}`；有登記的 repo 使用、10 分鐘內 fetch 過、不是 oberon 建立的時拒絕
- `GET /api/settings/claude`：`{memory, settings, statusline, items: [{key, files, bytes, source?, track?}], marketplaces: [{name, source}]}`
    - `items` 為加入的項目，`key` 為 `<種類>/<名稱>` (例 `skills/pdf`、`plugins/review-kit`)，名稱中的秘密遮蔽
    - `source`：`github:`、`gitlab:` 加入時固定的來源 (秘密遮蔽)，前端「換 commit」的預設值；本機路徑加入的沒有
    - `track`：以分支、tag 或 marketplace 加入時追蹤的來源，有它的項目可 `/update`
    - `marketplaces`：登錄的 marketplace，`source` 為登錄時的來源
- `POST /api/settings/claude/add` `{source, kind?, name?}`：`{token, items: [{item, replacing}], source, files: [{path, bytes, binary?, text?}], files_total, bytes_total, binaries, ignored, runs_code, note, expires_in, confirm?}`
    - `items`：要加入的項目；來源是放了多個 skill 的資料夾時有多個，確認時一起寫入。`ignored` 為不屬於任何 skill、沒有加入的檔案數
    - `files`：會執行程式的在前，再來是 `binary` (不是 UTF-8 或含 NUL) 的；不含 `text` 合計 128 KiB 內，超過時只有一部分，總數見 `files_total`、`bytes_total`；`runs_code` 最多 100 項
    - `text` 只在會執行程式的檔案：內容 (秘密遮蔽後，每個 16 KiB、合計 128 KiB 內；超過時截斷並在結尾標示 `… (truncated; read the rest in the source)`)
    - 請求的 `source`：`https://` 網址 (可見的 ASCII，最多 2040 bytes；host 與路徑由 core 檢查)、`github:`、`gitlab:` (`@<SHA>` 或 `:<分支或 tag>`，恰好一個) 或 `<plugin>@<marketplace>`；回覆的 `source` 為解析後固定到 commit SHA 的來源；`kind` 為 `skill`、`rule`、`command`、`agent`、`output-style`、`hook`、`plugin`
    - 不寫入；`token` 一次性，`expires_in` 秒內有效
- `POST /api/settings/claude/add/confirm` `{token, typed}`：`{item}` (多個項目以 `, ` 分隔)
    - 有 `confirm` 時 (`runs_code` 不為空，或有二進位檔) `typed` 要與預覽的 `confirm` (來源的 repo) 完全相同；`typed` 最多 256 bytes
- `POST /api/settings/claude/remove` `{item}`：`{item}`；`item` 為 `<種類>/<名稱>`
- `POST /api/settings/claude/update` `{item}`：與 `/add` 相同的預覽；以 `/add/confirm` 寫入
- `POST /api/settings/claude/marketplaces/add` `{source, name?}`：`{item}` (登錄的名稱)；`source` 規則同 `/add`
- `POST /api/settings/claude/marketplaces/remove` `{name}`：`{item}`
- `POST /api/settings/claude/marketplaces/browse` `{name}`：`{name, description, root, plugins: [{name, description, version?, status, item?, reason?}]}`
    - `status`：`not_installed`、`installed`、`update`、`unsupported`；`item` 為已加入的項目；`reason` 為不支援的原因；文字經秘密遮蔽與長度限制
- `POST /api/settings/claude/save` `{file, text, confirmed}`、`/api/environments/claude/save` `{name, file, text, confirmed}`：`{saved, needs_confirm}`
    - 有未確認的高風險欄位時 `saved: false`，不寫入
    - `needs_confirm` 列出這些欄位
- `POST /api/environments/secrets/set` `{environment, name, about, value, create}`：`{}`；body 上限 12 KiB (`EnvSecretSet`)。名稱不合規時 400 的 `field` 為 `name`；錯誤不含輸入的內容
- `POST /api/environments/secrets/unset` `{environment, name}`：`{}` (`EnvSecretUnset`)
- `POST /api/environments/secrets/pause`、`/api/environments/secret-files/pause` `{environment, names, paused}`：`{}`；1 到 32 個 (機密檔案 16 個)、不重複，整批改或都不改
- `POST /api/environments/secret-files/set` `{environment, name, about, data, mask, plain, create}`：`{}`；body 上限 192 KiB (`SecretFileSet`)。名稱不合規時 400 的 `field` 為 `name`；錯誤不含輸入的內容
- `POST /api/environments/secret-files/unset` `{environment, name}`：`{}` (`SecretFileUnset`)
- `POST /api/environments/secret-files/inspect` `{environment, name, data}` (`name` 為 `null` 表示新增；`data` 為 `null` 時看既有檔案目前的內容)：`{keys: [{key, default, masked, short}], always, binary, ssh_key, connector}` (`FileKeys`)；body 上限同 `set`
- `POST /api/environments/mcp/add` `{environment, name, url, secret}`：`{}` (`McpAdd`)。名稱或網址不合規時 400 的 `field` 為 `name` 或 `url`
- `POST /api/environments/mcp/remove` `{environment, name}`：`{}` (`McpRemove`)
- `POST /api/environments/ssh/scan` `{host}`：`{host_key, fingerprint, gitlab}`；`host` 為小寫的 `host:port` (`SshScan`)
- `POST /api/environments/ssh/add` `{name, environment, user, host, host_key}`：`{key, start}`；`key` 同 `EnvironmentView` 的 `ssh` (`SshAdd`)
- `POST /api/environments/ssh/remove` `{name}`：`{}` (`SshRemove`)
- `POST /api/environments/ssh/pause` `{names, paused}`：`{start}`；1 到 32 個、不重複，整批改或都不改
- `GET /api/forwards`：`[{environment, port, container_port, until_ms, permanent, active, db}]`
    - `port` 為主機 port，`container_port` 為容器內的 port
- `POST /api/forwards/start` `{environment, port, minutes, permanent, host_port?}`：`{}`；`host_port` 為 1024 到 65535，省略時同 `port` (`ForwardStart`)
- `POST /api/forwards/stop` `{port, environment?}`：`{}`；`port` 為主機 port，`environment` 省略時是 db 的 (`ForwardStop`)
    - 永久轉送的 `until_ms` 為 `null`；`db` 為 `true` 時是內建 PostgreSQL (`environment` 為空字串)
- `POST /api/forwards/db` `{port, minutes, permanent}`：`{until_ms}`：轉送內建 PostgreSQL 到主機的 `127.0.0.1:<port>`；停止用 `POST /api/forwards/stop`
- `GET /api/forwards/ports`：`[{environment, port, process}]`
    - `process` 為空字串
- `POST /api/tasks/mr`：`{id}`
- `POST /api/tasks/dispatch`：`{results: [{kind, project, iid, task_id, state, note}]}`；`state` 為 `queued` (排入分派佇列)、`assigned` (只建立並指定；排入失敗時 `note` 為原因)、`failed` (`note` 為原因，`task_id` 為 `null`)；WebUI 以專案 id 送出，已有進行中任務的項目為 `failed` (op `tasks.dispatch`)
- `GET /api/tasks?status=open|all&q=&agent=`：`TaskView[]`，含 `result`；最新的 200 筆，新的在前 (op `tasks.list`，args `{all, q, agent}`：`q` 規則同稽核的關鍵字，core 去掉前後空白後以不分大小寫比對遮蔽後的標題，空字串不篩選；`agent` 比對處理它的，沒有人處理時比對指派的)
- `POST /api/tasks` `{title, body}`：`{id}`
- `GET /api/approvals?status=pending|all`：`ApprovalView[]`
- `POST /api/approvals/{id}/approve|deny`：`{applied}`
    - `applied` 為直接套用的變更說明，沒有時為 `null`
    - 回覆的核准可帶 `{text, confirm?}` (`ReplyText`，1..=64 KiB；`confirm` 為 64 位小寫 hex)，送 `approvals.decide` 的 `text`、`confirm`；拒絕只能空 body 或 `{}`
- `GET /api/approvals/{id}/reply`：`ReplyView`：`{id, task_id, agent, kind, project, iid, body, sha256, status, edited}` (op `approvals.reply`)
- `GET /api/approvals/{id}/text`：`ApprovalFull`：`{id, status, summary, text}` (op `approvals.text`)
    - `summary` 不縮短；`text` 為核准後要送出的留言或 MR 描述全文，其他核准為 `null`
    - `ApprovalView` 的 `partial` 為 `true` (`false` 時省略) 表示清單的摘要沒有列出全部，前端核准前先讀這個
    - JSON 編碼後超過 900 KiB 時錯誤，改用 `uran approval show`
- `GET /api/tasks/{id}/drafts`：`DraftList`：`{total, drafts: [{id, note, truncated, path, line, reply, task_id, task_ended}]}`，最多 20 則 (op `tasks.drafts`，讀 GitLab)；`task_id` 為建立的任務 (不知道時 `null`)，`task_ended` 為該任務已取消或失敗
- `POST /api/tasks/{id}/drafts/publish`：body `{draft_ids}` (看過的 id，1 到 20 個，不重複)；`{published, total, failed?}` (中途失敗時 `failed` 為原因；op `tasks.draft_publish`，args `{id, draft_ids}`)
- `POST /api/tasks/{id}/drafts/delete` `{draft_id}`：`{}` (op `tasks.draft_delete`，args `{id, draft_id}`)
    - 多的欄位、`draft_id` 不是 1..=2^53−1 的整數都回 400
- `GET /api/audit?source=&days=&q=&page=&size=`：`{entries: AuditEntry[] (最多 size 筆), total}`
- `GET /api/settings/network`、`/packages`、`/secrets`：`NetworkEntry[]`、`PackageEntry[]`、`SecretView[]`
    - `NetworkEntry`：`{domain, include_subdomains, paused}`
- `GET /api/settings/access`：`AccessView`：`{home, web_cert_custom, web_cert_until_ms, hosts: [{name, destination, fingerprint, public_key, directs}], incoming, computers: [{name, fingerprint}], follows}`，不含私鑰與密碼
- `POST /api/settings/network/pause` `{domains, paused}`：`{still: [{domain, covered_by}]}`；1 到 500 個、不重複，整批改或都不改；`paused: false` 為恢復 (放寬)
- `POST /api/settings/packages/pause` `{packages: [{ecosystem, name}], paused}`：`{}`；規則同上
- `GET /api/settings/config`：`{entries: [{key, value, writable, pending, proposed}]}` (`proposed`：提案的原始值，遮蔽秘密；沒有提案或恢復預設時為 `null`)
    - `value` 為 boolean、number、string、string[]，未設定時為 `null`
    - `writable` 為 false 時唯讀
    - `pending` 表示有未過期、未作廢的提案
- `POST /api/settings/config` `{changes: [{key, value}]}`：`{saved, proposed}`：直接寫入與存成提案的鍵數
    - `value: null` 恢復預設
- `POST /api/settings/config/cancel` `{key}`：`{}`
- `POST /api/settings/config/check` `{changes: [{key, value}]}`：`{would_block, message}`：套用後是否停止處理 GitLab 任務；`message` 為警告文字，沒有時為 `null`；不寫入
- `GET /api/terms`：`{auth: "api_key"|"oauth", level, people, environments, message}`
    - `level`：`none`、`single` (訂閱且一人)、`blocked` (訂閱且多人)、`key_missing` (API key 但 `environments` 的容器沒有 key)
- `POST /api/settings/secrets` `{name, value}`：`{}`，不回傳值
- `POST /api/settings/secrets/copy` `{name, host}`：`{}`；core 把已存的值送到設定跟著這台的主機，不回傳值。不能以 `/api/h/…` 呼叫
- `GET /api/settings/version`：`{uran, claude_code, agent_image_built_ms, agent_image_stale_days, claude_code_update, claude_code_pending, uran_update, uran_homebrew, updates_checked_ms, claude_code_updating, claude_code_update_error}`
    - 取不到的為 `null`
    - `agent_image_stale_days` 為系統套件或 Playwright 元件 (較早的) 已安裝的天數，只在超過 `agent.image_max_age_days` 時有值
    - `claude_code_update`、`uran_update`：有新版時的版本；`claude_code_pending`：image 已有、容器還沒換上的版本
    - `updates_checked_ms`：最後一次兩者都查到的時間；`updates.check` 關閉時為 `null`
    - `claude_code_updating`：由 WebUI 開始的更新進行中；`claude_code_update_error`：它上次失敗的原因
- `GET /api/system`：`SystemView`：`{containers: ContainerStat[], cpus, mem_total, swap_total, swap_used, disk_total, disk_used, outdated: [{environment, sessions}]}`
    - `disk_total`、`disk_used`：主機上資料目錄所在磁碟的大小與已用 (bytes)，讀不到時為 `null`
    - `ws_disk_total`、`ws_disk_used`：workspace 在另一個磁碟時該磁碟的大小與已用，同一個磁碟或讀不到時為 `null`
    - `mem_available`：agent 容器內 `/proc/meminfo` 的 MemAvailable；`host_cpu_x10`：整台的 CPU 用量 (CPU% × 10)；讀不到時為 `null`
    - `outdated` 為設定已變更、待重建的 Environment 容器
    - `ContainerStat` 為 `{name, state, cpu_x10, mem_used, mem_limit, swap_used, swap_total, net_rx, net_tx, pids, ports}`
    - `cpu_x10` 為 CPU% × 10
    - `ContainerStat` 取不到的欄位為 `null`
- `GET /api/agents/usage`：`{agents: [{name, cpu_x10, mem, swap, background, procs: [{pid, command, cpu_x10, mem, seconds}]}]}`；`swap` 為程序的 VmSwap 合計 (bytes)
- `GET /api/tasks/{id}/events`：`{events: [{ts, actor, event}] (舊到新), url, kind, iid, repo_url, task}` (`kind`：`mr`、`issue`、`repo`、`manual`；`task` 同 `TaskView`)
    - `url` 只在 `gitlab.url` 之下時有值
- `GET /api/auto`：任務回合的狀態：`{agents: [{name, environment, running: AutoRun[]}], turn_minutes, gitlab_ready, waiting: [{task_id, title, agent, reason, origin}] (最多 100 筆), waiting_total (等待中的總數), history: AutoRun[] (新的在前), finished: [...] (完成序列，最多 100 筆), today_done, today_failed}`
    - `AutoRun` 為 `{run_id, agent, session, slot, task_id, task_title, started_ms, ended_ms, result, origin, usage}`；`session` 為 16 個小寫 hex 或空字串，`slot` 為 0..=999 的整數 (0 為沒有編號)，其他值整個回覆拒絕
    - `origin` 為 `{kind, project, iid, url}` 或 `null`：`kind` 為 `mr`、`issue`、`repo`、`manual`；`url` 只在 `gitlab.url` 之下時有值
    - `usage` 為 `{tools, failures, input_tokens, output_tokens, last_tool, last_ms}` 或 `null`：這個 session 自開始起 hook 回報的用量，沒有 session id 或沒有回報時為 `null`
- `GET /api/audit/summary?days=`：`{tool_calls, tool_failures, rejected_tools, egress, egress_blocked, package_requests, package_denied, unparsed, missing}`
- `GET /api/audit/records?…`：`{entries: [{ts, agent, name, group, detail, outcome}], total}`，見下表
- `GET /api/audit/host?…`：同 `GET /api/audit`
- `GET /api/pending`：`[{kind, count, at_ms, task_id?}]`
    - `kind` 為 `image_stale`、`claude_code_update`、`uran_update`、`network_disallowed`、`migration`、`secret_missing`、`proposals`、`learn_review`、`start_needed`、`web_cert_expiring`、`web_cert_expired`、`not_encrypted`、`decoy`、`questions`、`drafts`、`chat_permit`
    - `questions`：agent 等待回答的提問數；`task_id` 為最早的提問所屬的任務
    - `drafts`：bot 建立、還沒送出或刪除的 draft note 數 (依任務事件)；`task_id` 為最早那則所屬的任務
    - `chat_permit`：對話中等待回答的權限詢問數
    - 其他種類省略 `task_id`
    - `image_stale`：天數；`web_cert_expiring`：自備憑證剩下的天數；`decoy`：鎖住的 Environment 數
    - `at_ms`：發生的時間 (系統套件或 Playwright 元件的安裝、第一次查到新版、最新提案的建立、學習模式的結束、最新的鎖、最早的提問、自備憑證的到期)，沒有時為 `null`
- `GET /api/logs?service=&lines=`：`{entries: [{ts_ms, source, message}]}`，舊到新
    - `ts_ms` 讀不出時間時為 `null`
- `GET /api/learn`：`{state, started_ms, until_ms}`
    - `state` 為 `off`、`active`、`review`
- `GET /api/learn/review`：`{items: [{ecosystem, name, versions, count, first_ms, last_ms, clients, similar_to}], truncated, skipped}`
    - `truncated`：下載紀錄達到報表的上限，可能有套件沒有列出；`skipped`：名稱不合法而略過的 (最多 50 個)
    - `versions` 最多 20 個
    - `clients` 為來源 Environment
    - `similar_to` 為疑似 typosquat 的比對對象，沒有時為 `null`
- `POST /api/learn/start` `{minutes}`、`POST /api/learn/apply` `{packages: [{ecosystem, name}]}`：`{}`
- `POST /api/settings/packages/remove` `{packages: [{ecosystem, name}]}`：`{}`：1 到 500 個、不重複 (`PackagesRemove`)，op `packages.remove` 一次移除，有一個不在白名單就整批不移除
- `POST /api/agents/file` `{name, file, text, base}`：`{text, sha256}` (存好的內容，遮蔽後；`sha256` 為接著儲存的 `base`)；`base` 為 64 個小寫 hex，與目前檔案 (遮蔽後) 的 SHA-256 不符時 409 (op `agents.file`)
- `GET /api/agents/memories?name=&q=`、`GET /api/agents/memory?name=&file=`、`POST /api/agents/memory/save` `{name, file, text, base}`、`POST /api/agents/memory/delete` `{name, file, base}`、`POST /api/agents/memory/backup` `{name}`：Agent 的記憶；`file` 為檔名，不含路徑 (op `agents.memories`、`agents.memory`、`agents.memory_save`、`agents.memory_delete`、`agents.memory_backup`)
- `POST /api/system/update-claude` `{}`：`{}`；在背景執行 `uran update claude` (op `system.update_claude`)
- `POST /api/system/apply`：`{applied, waiting}`：立即重建的、等 session 結束後重建的 Environment
- `GET /api/system/restart/status`：`{needed, updated, restart, phase, turns, services, web, last, follows?}`；`follows` 為這台的設定跟著哪一台 (沒有取名為空字串)；`phase` 為 `idle`、`waiting`、`running`，`last` 為 `{at_ms, auto, error}` 或 `null` (op `system.restart_status`)
- `POST /api/system/restart` `{action}`：`{}`；`action` 為 `wait`、`now`、`cancel` (op `system.restart`)
- `GET /api/sessions`：`[{current, created_ms, last_ms}]`
    - 新登入的在前，不含 id 與 token
- `POST /api/sessions/revoke-others`：`{revoked}`
- `GET /api/chats?status=open|all`：`{chats: ChatView[], truncated}`：`ChatView` 為 `{id, agent, environment, origin, state, task_id, title, turn, created_ms, updated_ms, permit, parent, report, threads, queued, plan, model, effort?, quota_wait?}` (`quota_wait`：`{window, resume_ms, attempts, source, note?}`，等配額重置時才有)；`plan` 為 `{done, total, current, steps: [{text, status}]}` 或 `null` (清單的 `steps` 為空，事件頁帶完整項目)；未封存的在前，見[計畫](../../../docs/web/chats.md#計畫)，最近有活動的在前，最多 200 段；`truncated` 為還有更舊的對話沒有列出
    - `state`：`running`、`waiting`、`idle`、`review`、`failed`、`closed` (已封存)；`origin`：`web`、`auto`
    - `parent` 為主對話的 id (不是 Thread 時為 `null`)；`report` 為 Thread 最後一次回報 `{status, summary, ts_ms}` (摘要遮蔽秘密)，沒有時為 `null`；`threads` 為開過的 Thread 數
    - `queued` 為回合進行中排入的訊息 `[{id, text, created_ms}]`，只有事件頁帶上；`model` 為最近一個回合實際使用的模型 (還沒有回合時為 `null`，Thread 為指定的)；`effort` 為 Thread 指定的 effort (沒有指定時省略)
    - `permit` 為等待中的權限詢問 `{request_id, tool, input, truncated, sha256, expires_ms, grantable?}` (`input` 遮蔽秘密、截到 16 KiB；`grantable` 為可以暫時或永久允許的規則)，沒有時為 `null`
- `GET /api/chats/events?id=&after=`：`{chat: ChatView, events: ChatEvent[], more}`，`after` 之後最多 200 個事件
    - `ChatEvent` 為 `{seq, ts_ms, turn, kind, from?, text?, tool?, input?, error, allow?, duration_ms?, input_tokens?, output_tokens?, truncated, images?, replies?}` (省略的欄位為沒有值)
    - `kind`：`user`、`notice`、`text`、`tool_use`、`tool_result`、`permit`、`turn_end`；`user` 的 `from` 為主對話的 Agent (主對話給 Thread 的一句)；`permit` 的 `allow` 為 `null` (詢問中)、`true`、`false`
    - `images` 只在 `tool_result`：`[{mime, width, height, bytes, offset, sha256, skipped?}]`；`skipped` 為沒有保存的原因 (`off`、`type`、`size`、`pixels`、`count`、`full`、`error`)
- `GET /api/chats/image?id=&seq=&n=&part=`：`{mime, data, parts}`：圖片的一段 (512 KiB，各自以標準 base64 編碼)；`mime` 為 `image/png`、`image/jpeg`、`image/webp`、`image/gif`，已清除時 `parts` 為 0
- `GET /api/chats/file?id=&path=`：`{state, path, host_path, bytes, text, truncated, matches, app}`：檢視 Agent 提到的檔案；`path` 1–1024 bytes、單行、沒有看不見的字元，能不能讀由 core 判斷
- `POST /api/chats/files` `{id, paths}`：`{there: (boolean | null)[]}`：路徑還在不在；`paths` 1–50 個，每個同上。回答的數量與詢問的不同時 502
- `POST /api/chats/file-open` `{id, path, reveal}`：`{state, copy, matches}`：在主機上以固定的 App 開啟；`path` 同上
- `GET /api/chats/artifacts?id=&artifact=`、`GET /api/chats/artifact?id=&version=&part=`、`POST /api/chats/artifact/open`、`/api/chats/browser…`：見[Artifact 與專案網站](../../../docs/web/artifacts.md#前端-api)與[對話](../../../docs/web/chats.md#前端-api)
- `GET /api/chats/threads?id=`：`{threads: ChatView[], truncated}`：主對話的所有 Thread (含已封存的)，最近有活動的在前
- `GET /api/chats/diff?id=&repo=：`{repos, diff, truncated, running}`：Agent 登記的 repo、`git diff` (遮蔽秘密，最多 2 MiB；超過時只留前面的完整行，`truncated` 為 `true`)、Environment 的容器是否在執行 (沒在執行時 `diff` 為空字串，不讀取)
- **`POST /api/chats/start` `{agent, text, request?}` 或 `{agent, task_id, chat_id?}`**：`{id}`
- `POST /api/chats/send` `{id, text, request?}` (`request` 為 UUID，同一個只執行一次；回合進行中或等配額重置時排入，回合結束或續跑時合併送出)、`/resume_now` `{id}` (等配額重置的對話現在續跑)、`/resume_cancel` `{id}` (取消續跑)、`/unqueue` `{id, queue_id}` (取消排入)、`/stop` `{id}`、`/close` `{id}` (封存)、`/reopen` `{id}` (取消封存)、`/permit` `{id, request_id, allow, grant?}` (`grant`：`hour`、`chat`、`always`，只限 `permit.grantable` 有值的詢問)：`{}`
- `GET /api/settings/upstreams`：`UpstreamView[]`：`{ecosystem, position, name, url, auth, secret, credential_set, ca, allow_http, public_redirect, default}`；不含憑證與 CA 的內容
    - 沒有設定時只有 `default: true` 的公有 registry
- `POST /api/settings/upstreams` `{ecosystem, name, url, auth, credential?, ca?, allow_http?, public_redirect?}`：`{}`，不回傳憑證
- `POST /api/settings/upstreams/remove` `{ecosystem, name}`、`/order` `{ecosystem, names}`、`/redirect` `{ecosystem, name, public_redirect}` (`deny`、`next`)：`{}`
- `POST /api/repos/remove` `{agent, path}`：`{}`；`path` 為清單上的原樣
- `GET /api/settings/migrations`：`[{id, name, reason}]`，等待確認的遷移 (最多一個)
- `POST /api/settings/migrations/apply` `{name}`：`{}`；下次 `uran start` 生效
- GitLab 頁 (行為見 [docs/web/gitlab.md](../../../docs/web/gitlab.md))：查詢參數全部都要有，選填的可以空著 (空著的不送給 core)
    - `GET /api/gitlab/list?kind=&state=&project=&q=&labels=&author=&assignee=&reviewer=&milestone=&draft=&target=&updated=&sort=&page=`：`labels` 以逗號分隔
    - `GET /api/gitlab/item?kind=&project=&iid=&section=&page=&q=`；`GET /api/gitlab/milestones?project=&q=`；`GET /api/gitlab/mine?tab=`；`GET /api/gitlab/watch`
    - 回應為 core 的結果 (已遮蔽秘密、標示不可信)，以 `proto` 的 `gitlab_view` 嚴格解析後再序列化 (多的欄位、型別不符為 502)
    - `POST /api/gitlab/update`：core 的結果 (`confirm` 選用，`comment`、`edit`、`create_mr` 用)；`POST /api/gitlab/watch`、`/seen`：`{}`
    - 可訂閱的 `/api/gitlab/mine`、`/api/gitlab/watch` 每 60 秒抓取一次
- `GET /api/hosts`：`HostView[]`：`{name, destination, state, uran?, why?, follow?, since_ms, retry_ms?, latency_ms?, synced_ms?, unsent}`；`since_ms` 為連上或斷線的時間，`unsent` 為等它連上才送的 Agent 訊息數；`follow` 為它的設定跟著這台時的狀況 `{done, problem?, restart, waiting, missing, extras, kept}`；`state` 為 `connecting`、`connected`、`failed` (`why` 為原因)、`version` (兩邊的協定不同)
- `POST /api/follow/drop` `{environment?, kind, value}`：`{}`；設定跟著別台時，移除只在這台允許的一項。`kind` 為 `domain`、`npm`、`nuget`、`pypi`、`forward`、`component` (op `follow.drop`)
- `POST /api/hosts/port` `{host, port, local_port?}`：`{}`；其他主機的轉送 `port` 在這台電腦用哪個 port，省略 `local_port` 時自動選
- `/api/h/<主機>/…`：在加入的主機執行，回應相同
- `POST /api/stream` `{topics: string[]}`：`text/event-stream`；事件見下表
- **其他 POST**：`{}`，不轉送 core 的結果

其他 POST 是：取消、送回佇列、轉移、解除誘餌檔的鎖 (`{name}`)、白名單的加入與移除、Agent 與 Environment 的儲存、改名 (`{name, to}`) 與刪除、讓 Agent 修改的開始、結束與檢視、轉送、學習模式的停止、CSP 報告。

`audit.records` 的欄位 (args 的 `outcome` 為 `all`、`failed`、`blocked`、`denied`，只收這種紀錄有的)：

| kind | agent | name | group | detail | outcome |
|---|---|---|---|---|---|
| `tools` | agent | tool | — | 參數摘要 | `ok`、`failed`、空白 |
| `rejected` | agent | tool | — | 參數摘要 | 拒絕的來源 |
| `hosts` | 來源 IP | host[:port] | method | bytes | `allowed`、`blocked` |
| `packages` | — | 套件 | 生態系 | `<kind> <版本>` | `allow`、`failed:<原因>`、`deny:<原因>` |

沒有參數的 POST 送 `{}`，空 body 也接受。

即時更新的串流 (行為見 [docs/web/README.md](../../../docs/web/README.md#即時更新))：

| 內容 | 格式 |
|---|---|
| 資料 | `event: data\ndata: {"topic": <請求中的字串>, "status": <狀態碼>, "age": <開始取這份資料至今的毫秒數>, "body": <該 GET 的回應 JSON>}\n\n` |
| | `data` 只有一行 |
| 保持連線 | `: ping\n\n` |
| 結束 | 關閉連線，沒有結束事件；前端重新連線時以一般 API 的 401、403 得知原因 |
| `topics` 不合格 | 400，`field` 為 `topics` |
| | 不是陣列、0 個或超過 32 個、不是字串、不是可訂閱的 API、查詢參數不合格、字串完全相同的重複 |

- **4xx、5xx**：`{error, field?}`
    - `field` 為不合格的欄位：`user`、`password`、`title`、`body`、`domain`、`name`、`ecosystem`、`status`、`source`、`days`、`q`、`page`、`size`、`query`、`changes`、`key`、`value`、`kind`、`agent`、`category`、`origin`、`event`、`service`、`lines`、`minutes`、`packages`、`range`、`topics`
    - 未知欄位、重複的 key、型別等結構不符時，沒有 `field`
- **內容像金鑰**：409，`{error, key_warning: {confirm, hits: [{field, line, kind}], total}}`；core 的結果帶 `key_warning` 時 (`gitlab.update`、`approvals.decide`)，還沒有執行 (行為見 [docs/web/gitlab.md](../../../docs/web/gitlab.md#內容像金鑰))
- **core 拒絕**：409，`error` 為 core 的訊息
    - 訊息最多 300 字元
    - 訊息中的控制、bidi、零寬字元換成 `�`，換行換成空白
    - 訊息含 `unknown field` 時，加上執行 `uran start` 的提示；提示不計入 300 字元
- **core 回覆結構不符**：502，訊息提示執行 `uran start`
- **登入退避中**：429 + `Retry-After` (秒)

## 控制通道

訊息的方向、格式與每行上限見 [docs/web/api.md](../../../docs/web/api.md#控制通道-core--titania)。訊息型別在 `proto` 的 `wire` 模組。titania 端的細節：

- **init**：`{"init":{"user","password_hash","cert_pem","key_pem","artifact_cert_pem","artifact_key_pem","port","hostname","idle_minutes","max_hours"}}`
    - `hostname` 省略時為 `localhost`；`idle_minutes`、`max_hours` 省略時為 30、12
    - Host 與 Origin 以 `<hostname>:<port>` 位元組完全相等比對
- **init 不合格：關閉連線，不更新設定**：不是 argon2id 的 PHC 字串
    - 憑證或私鑰不能用、私鑰與憑證不配對
    - 葉憑證的 SAN 不涵蓋 `hostname`
    - `hostname` 不符合 `WebHost` 的規則：小寫 DNS 名稱、`localhost` 或含 `.`，不接受 IP、尾點、萬用字元、埠號
    - port < 1024
    - `idle_minutes` 不在 5..=480
    - `max_hours` 不在 1..=72
- **回覆不合格：中斷通道，fail closed**：`ok` 與 `result` / `error` 不一致
    - 未知欄位
    - 超過上限或非 UTF-8
- **未知 `id` 的回覆**：忽略，例如逾時後才到的回覆
- **結果解析**：以 proto 的 view 嚴格解析
    - 不符時該請求回 502
- **`csp.report` 的 actor**：init 的帳號
    - 報告由瀏覽器送出，沒有 session
- **WebUI 事件**：不等回覆，core 斷線時操作照常
    - `session.login`：登入成功後
    - `session.logout`：`{reason, count}`
    - `reason` 為 `user`、`idle`、`expired`、`others`、`evicted`、`replaced`
    - `web.view`：`{path, query}`，路徑與正規化的參數，最多 512 bytes
    - `web.suppressed`：`{logins, logouts, views}`，沒送到的數量
    - `web.suppressed` 各項 0 到 1,000,000，至少一項大於 0
- **等待時間**：寫入類 90 秒
    - `audit.summary`、`audit.records`、`learn.review` 要啟動報表容器或重建 Portia，90 秒
    - `claude.add`、`claude.update`、`claude.market_add`、`claude.market_browse` 要啟動 oberon-github 或逐檔讀取 GitLab，10 分鐘
    - 其他 15 秒
